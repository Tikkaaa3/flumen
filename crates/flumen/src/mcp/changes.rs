//! What AI apps saved to the notes Connect copies into them (Preferences,
//! Skills, and each project's `Index`): each change as Settings lists it
//! under **Recent AI changes**, with Undo, and the one-use tokens that let
//! an app make a crucial change once the user said yes in the chat.
//!
//! The list is a convenience, not a lock: the apps get every change at
//! once. It keeps the last [`KEPT_MAX`] in [`FILE`], written whole and
//! atomically. Each change keeps the version of the note from before it,
//! pinned in the store's pinned-versions folder, so Undo restores it as
//! History's restore does.

use crate::i18n::tr;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use flumen_model::{FolderEdit, FolderEditKind, FolderId, FolderPlace, SpaceId, Timestamp};
use serde_json::{Value, json};

use super::shared::{Entry, Side, line_diff};
use super::tools::Host;

/// The file in the data folder that keeps the list.
pub const FILE: &str = "ai-changes.json";
/// How many changes the list keeps.
pub const KEPT_MAX: usize = 200;
/// The most diff lines a change keeps.
const LINES_MAX: usize = 400;
/// The most characters of a summary.
const SUMMARY_MAX: usize = 60;
/// How long a confirm token lasts.
pub const CONFIRM_FOR_MS: i64 = 10 * 60 * 1000;

/// One change an AI app saved to a shared note.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Change {
    pub id: u64,
    pub at: Timestamp,
    /// The app, by the name Connect knows it by ("Claude Code").
    pub app: String,
    pub note: SpaceId,
    /// The note's path, as AI apps name it.
    pub path: String,
    /// What happened, in one short line: "added 1 line".
    pub what: String,
    /// The change in a few words: its first new line, quoted.
    pub summary: String,
    /// The change itself, line by line, with the lines around it.
    pub lines: Vec<(Side, String)>,
    /// The whole note's fingerprint right after the change (its name,
    /// folder, place in or out of the Trash, text, tags, other names, and
    /// details), so Undo knows whether it changed since.
    pub after: String,
    /// The pinned version of the note from before the change, for Undo.
    /// `None` when the note is new, or no version was pinned.
    pub pin: Option<String>,
    /// The change made the note, or brought it into a shared place.
    pub made: bool,
    /// The note was in the Trash before the change, so Undo puts it back
    /// there.
    pub was_trashed: bool,
    /// The user said yes to it in the chat, as the app says.
    pub confirmed: bool,
    /// Undo restored the note as it was before.
    pub undone: bool,
    /// A change to a whole folder (moved, renamed, or removed), which Undo
    /// puts back: `note` is then no note (all zeros), `path` the folder's.
    pub folder: Option<FolderEdit>,
}

/// A folder change a tool made in the open call, recorded once the call is
/// kept ([`Changes::stage_folder`]).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StagedFolder {
    pub edit: FolderEdit,
    /// The folder's path now, or before it was removed.
    pub path: String,
    /// What happened, as "moved the folder from AI/Topics/Rust".
    pub what: String,
}

/// The note id a folder change carries: none.
pub fn no_note() -> SpaceId {
    SpaceId::from_bytes(&[0; 16]).expect("sixteen bytes make an id")
}

impl Change {
    /// The receipt a tool's reply carries.
    pub fn receipt(&self) -> Value {
        json!({ "path": self.path, "change": self.what, "summary": self.summary })
    }

    /// Flumen's notice of it, as `Claude Code saved to Preferences/Git:
    /// "Run tests before pushing."`.
    pub fn notice(&self) -> String {
        if self.folder.is_some() {
            return trf!(
                "{app} changed the folder {folder}: {what}",
                app = self.app,
                folder = self.path,
                what = self.what
            );
        }
        trf!(
            "{app} saved to {note}: {summary}",
            app = self.app,
            note = self.path,
            summary = self.summary
        )
    }
}

/// One note a call changed, before it is recorded: what Connect copied of
/// it before and copies now, whether it is in the Trash now, its whole
/// fingerprint now, and whether it was in the Trash before.
#[derive(Clone, Debug)]
pub struct Draft {
    pub note: SpaceId,
    pub was: Option<Entry>,
    pub now: Option<Entry>,
    pub trashed: bool,
    pub after: String,
    pub was_trashed: bool,
}

impl Draft {
    /// Its path as AI apps name it.
    pub fn path(&self) -> String {
        self.now
            .as_ref()
            .or(self.was.as_ref())
            .map(Entry::path)
            .unwrap_or_default()
    }

    /// Whether only its path changed: its name and text are the same, and
    /// it is still a shared note, out of the Trash.
    pub fn only_moved(&self) -> bool {
        match (&self.was, &self.now) {
            (Some(was), Some(now)) => {
                !self.trashed && !self.was_trashed && was.title == now.title && was.body == now.body
            }
            _ => false,
        }
    }

    /// What it did, its summary, and its lines.
    pub fn describe(&self) -> (String, String, Vec<(Side, String)>) {
        describe(self.was.as_ref(), self.now.as_ref(), self.trashed)
    }
}

/// Why Undo didn't put a change back.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum NotUndone {
    /// The note changed after the app saved to it: History has each
    /// version, so the user picks there.
    Changed {
        note: SpaceId,
        path: String,
    },
    Failed(String),
}

impl NotUndone {
    pub fn said(&self) -> String {
        match self {
            NotUndone::Changed { path, .. } => trf!(
                "{note} changed after that, so Undo would lose the newer change; open its History to pick a version.",
                note = path
            ),
            NotUndone::Failed(why) => why.clone(),
        }
    }
}

/// Undo of change `id` in Recent AI changes: the note goes back to the
/// version pinned just before it, as History's restore does, with its name
/// and folder; one the app made goes to the Trash. Refused when the note
/// reads otherwise than the app left it, judged again in the one step that
/// puts it back. The user's step, not the app's.
pub(super) async fn undo<H: Host>(host: &mut H, tag: &str, id: u64) -> Result<Change, NotUndone> {
    let folder = host
        .changes(|changes| changes.get(id).cloned())
        .flatten()
        .filter(|change| change.folder.is_some() && !change.undone);
    if let Some(change) = folder {
        return undo_folder(host, change);
    }
    let ready = ready(host, tag, id).await?;
    if ready.back {
        host.changes(|changes| changes.undone(id));
        return Ok(ready.change);
    }
    let now = host.now();
    let change = host.lib_mut(|lib| put_back(lib, ready, tag, now))?;
    host.changes(|changes| changes.undone(id));
    Ok(change)
}

/// Undo of a folder change: the folder goes back where it was, with its
/// name, or a removed one comes back. Refused while the folder reads
/// otherwise than the app left it.
fn undo_folder<H: Host>(host: &mut H, change: Change) -> Result<Change, NotUndone> {
    let Some(edit) = change.folder.clone() else {
        return Err(NotUndone::Failed(
            tr("Flumen kept no version from before this change.").to_owned(),
        ));
    };
    let now = host.now();
    host.lib_mut(|lib| lib.undo_ai_folder_edit(&edit, now))
        .map_err(|_| {
            NotUndone::Failed(trf!(
                "The folder {folder} changed after that, so Undo can’t put it back.",
                folder = change.path
            ))
        })?;
    host.changes(|changes| changes.undone(change.id));
    Ok(change)
}

/// What Undo of a change reads before it puts the note back.
pub(super) struct Ready {
    change: Change,
    /// The note as the store has it, when its text wasn't in memory (one
    /// in the Trash after a restart): what its fingerprint is taken from,
    /// and what it loads with.
    stored: Option<Result<flumen_model::Document, flumen_store::LoadError>>,
    /// The version pinned before the change, and its card.
    pinned: Option<(flumen_model::Document, Option<flumen_model::VersionCard>)>,
    /// The note reads as it did before the change already, as when Undo of
    /// a later change relabelled a link in it back: nothing to put back.
    back: bool,
}

/// Reads what Undo of change `id` needs, and refuses early when the note
/// changed since.
pub(super) async fn ready<H: Host>(host: &mut H, tag: &str, id: u64) -> Result<Ready, NotUndone> {
    let failed = |why: &str| NotUndone::Failed(why.to_owned());
    let change = host
        .changes(|changes| changes.get(id).cloned())
        .flatten()
        .ok_or_else(|| failed(tr("That change is no longer in Recent AI changes.")))?;
    if change.undone {
        return Err(failed(tr("That change is undone already.")));
    }
    host.load_shared(tag).await;
    let note = change.note;
    let layout = host
        .lib(|lib| lib.space(note).map(|n| n.layout()))
        .ok_or_else(|| failed(tr("That note is gone.")))?;
    // A note in the Trash never needs its text, so ask for it whenever
    // it isn't in memory.
    let stored = match host.lib(|lib| lib.document(note).is_none()) {
        true => Some(host.store().load_document(note, layout).await),
        false => None,
    };
    let mut ready = Ready {
        change,
        stored,
        pinned: None,
        back: false,
    };
    let changed = host.lib(|lib| ready.unchanged(lib)).err();
    if let (Some(why), None) = (&changed, &ready.change.pin) {
        return Err(why.clone());
    }
    if let Some(file) = &ready.change.pin {
        let path = host
            .changes(|c| c.pins_dir().join(file))
            .unwrap_or_default();
        let pinned = host
            .store()
            .read_pinned(&path, note, layout)
            .await
            .map_err(|why| {
                NotUndone::Failed(trf!(
                    "Flumen couldn’t read the version it kept from before ({why}).",
                    why = why
                ))
            })?;
        ready.pinned = Some(pinned);
    }
    if let Some(why) = changed {
        match host.lib(|lib| ready.is_back(lib)) {
            true => ready.back = true,
            false => return Err(why),
        }
    }
    Ok(ready)
}

impl Ready {
    /// Whether the note reads as the pinned version from before the change
    /// already, in the folder and Trash state it had then.
    fn is_back(&self, lib: &crate::shell::AppLibrary) -> bool {
        let note = self.change.note;
        let Some((doc, card)) = &self.pinned else {
            return false;
        };
        let Some(space) = lib.space(note) else {
            return false;
        };
        let stored = self.stored.as_ref().and_then(|s| s.as_ref().ok());
        space.is_active() != self.change.was_trashed
            && card
                .as_ref()
                .is_none_or(|card| lib.space_folder(note) == card.folder)
            && super::tools::digest_as(lib, note, doc)
                == super::tools::digest_with(lib, note, stored)
    }

    /// Refuses when the note reads otherwise than the app left it.
    fn unchanged(&self, lib: &crate::shell::AppLibrary) -> Result<(), NotUndone> {
        let note = self.change.note;
        let stored = self.stored.as_ref().and_then(|s| s.as_ref().ok());
        match super::tools::digest_with(lib, note, stored) == self.change.after {
            true => Ok(()),
            false => Err(NotUndone::Changed {
                note,
                path: self.change.path.clone(),
            }),
        }
    }
}

/// Puts the note of `ready` back, in one step: refused, with nothing
/// changed, when the note changed since `ready` was read.
pub(super) fn put_back(
    lib: &mut crate::shell::AppLibrary,
    ready: Ready,
    tag: &str,
    now: Timestamp,
) -> Result<Change, NotUndone> {
    let failed = |why: &str| NotUndone::Failed(why.to_owned());
    if ready.back {
        return Ok(ready.change);
    }
    ready.unchanged(lib)?;
    let Ready {
        change,
        stored,
        pinned,
        ..
    } = ready;
    let note = change.note;
    match pinned {
        Some((doc, card)) => {
            // Out of the Trash first: only an active note loads and
            // restores. A failure puts it back there.
            let trashed = lib.space(note).is_some_and(|n| !n.is_active());
            if trashed {
                lib.restore_space(note, now);
            }
            let loaded = match (lib.needs_document(note), stored) {
                (false, _) => Ok(()),
                (true, Some(stored)) => crate::loads::attach(lib, note, stored, now),
                (true, None) => Err(tr("its text isn’t loaded").to_owned()),
            };
            if let Err(why) = loaded {
                if trashed {
                    lib.trash_space(note, now);
                }
                return Err(NotUndone::Failed(trf!(
                    "Flumen couldn’t load the note ({why}).",
                    why = why
                )));
            }
            if !lib.restore_version(note, &doc, now) {
                if trashed {
                    lib.trash_space(note, now);
                }
                return Err(failed(tr("Flumen couldn’t put that version back.")));
            }
            if let Some(card) = card {
                // A note moved out of a shared folder isn't shared now,
                // and a restore never shares one again: Undo puts it
                // back where it was, which is.
                if lib.space_folder(note) != card.folder {
                    let _ = lib.set_space_folder(note, card.folder);
                }
                lib.restore_card(note, &card, tag, now);
            }
            // A note the change brought back from the Trash goes back
            // there.
            if change.was_trashed {
                lib.trash_space(note, now);
            }
        }
        None if change.made => lib.trash_space(note, now),
        None => {
            return Err(failed(tr(
                "Flumen kept no version from before this change.",
            )));
        }
    }
    Ok(change)
}

/// A crucial change an app was told to ask the user about.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Pending {
    hash: String,
    connection: String,
    until: Timestamp,
}

/// Why a `confirm` token was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refused {
    /// No such token, or it was used.
    Unknown,
    Expired,
    /// Another connection asked for it.
    OtherConnection,
    /// The call, or the note, isn't what was asked about.
    Different,
}

impl Refused {
    pub fn why(self) -> &'static str {
        match self {
            Refused::Unknown => "this confirm token isn't one Flumen gave, or it was used already",
            Refused::Expired => "this confirm token is more than 10 minutes old",
            Refused::OtherConnection => "this confirm token was given to another connection",
            Refused::Different => {
                "the call or the note isn't what the user was asked about: it changed since"
            }
        }
    }
}

/// The record of AI changes, and the tokens waiting for a yes.
pub struct Changes {
    data_dir: PathBuf,
    list: Vec<Change>,
    next: u64,
    pending: HashMap<String, Pending>,
    /// Why the list couldn't be saved, when it couldn't.
    unsaved: Option<String>,
    /// The list loaded, so pins it doesn't keep may go. Not after a load
    /// that failed: those pins may be the user's only way back.
    prune: bool,
    /// Why the list on disk couldn't be read and stays where it is: it is
    /// never written over.
    unreadable: Option<String>,
    /// The log said the kept-aside list is past [`KEEP_BAD_FOR`].
    told_bad: std::sync::atomic::AtomicBool,
    /// The folder changes of the call running now, recorded when it is
    /// kept and forgotten when it is taken back.
    staged: Vec<StagedFolder>,
}

/// How long the pins stay after a list that couldn't be read was kept
/// aside: the user's way back, until the list is plainly forgotten.
const KEEP_BAD_FOR: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);

impl Changes {
    /// The list kept in `data_dir`; an empty one when there is none. One
    /// that isn't a list is kept aside as `ai-changes.json.bad`, and the
    /// pinned versions stay while that file is there, for up to 30 days
    /// after it was kept aside. One that can't be read at all stays where
    /// it is and is never written over.
    pub fn load(data_dir: &Path) -> Changes {
        let path = data_dir.join(FILE);
        let mut unreadable = None;
        let (list, loaded) = match std::fs::read(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Vec::new(), true),
            Err(e) => {
                unreadable = Some(e.to_string());
                (Vec::new(), false)
            }
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(value) if value["changes"].is_array() => (
                    value["changes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(change_from_json)
                        .collect::<Vec<_>>(),
                    true,
                ),
                _ => {
                    match std::fs::rename(&path, bad_file(data_dir)) {
                        // A move keeps the time it was last written:
                        // its time now says when it was kept aside.
                        Ok(()) => {
                            let _ = std::fs::File::options()
                                .write(true)
                                .open(bad_file(data_dir))
                                .and_then(|f| f.set_modified(std::time::SystemTime::now()));
                        }
                        Err(e) => unreadable = Some(e.to_string()),
                    }
                    (Vec::new(), false)
                }
            },
        };
        let next = list.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        Changes {
            data_dir: data_dir.to_path_buf(),
            list,
            next,
            pending: HashMap::new(),
            unsaved: None,
            prune: loaded,
            unreadable,
            told_bad: Default::default(),
            staged: Vec::new(),
        }
    }

    /// Keeps a folder change of the call running now, to record when the
    /// call is kept.
    pub fn stage_folder(&mut self, staged: StagedFolder) {
        self.staged.push(staged);
    }

    /// Whether the call running now changed a folder.
    pub fn has_staged(&self) -> bool {
        !self.staged.is_empty()
    }

    /// Forgets the folder changes of a call that was taken back.
    pub fn drop_staged(&mut self) {
        self.staged.clear();
    }

    /// Records the folder changes of the call just kept, by `app`. Gives
    /// the new changes, oldest first.
    pub fn record_folders(&mut self, app: &str, confirmed: bool, at: Timestamp) -> Vec<Change> {
        let staged = std::mem::take(&mut self.staged);
        let mut out = Vec::new();
        for staged in staged {
            out.push(Change {
                id: self.next,
                at,
                app: app.to_owned(),
                note: no_note(),
                path: staged.path,
                summary: staged.what.clone(),
                what: staged.what,
                lines: Vec::new(),
                after: String::new(),
                pin: None,
                made: false,
                was_trashed: false,
                confirmed,
                undone: false,
                folder: Some(staged.edit),
            });
            self.next += 1;
        }
        if !out.is_empty() {
            self.list.extend(out.iter().cloned());
            let over = self.list.len().saturating_sub(KEPT_MAX);
            self.list.drain(..over);
            self.save();
        }
        out
    }

    /// The changes, newest first.
    pub fn list(&self) -> impl Iterator<Item = &Change> {
        self.list.iter().rev()
    }

    pub fn get(&self, id: u64) -> Option<&Change> {
        self.list.iter().find(|c| c.id == id)
    }

    /// Why the list couldn't be saved, when it couldn't.
    pub fn unsaved(&self) -> Option<&str> {
        self.unsaved.as_deref()
    }

    /// Where each change's version from before it is pinned.
    pub fn pins_dir(&self) -> PathBuf {
        self.data_dir.join(flumen_store::PINNED_DIR)
    }

    /// Records what one call by `app` changed in the shared notes
    /// (`drafts`), with the versions pinned before it (`pins`, each note's
    /// file). Gives the new changes, oldest first.
    pub fn record(
        &mut self,
        drafts: &[Draft],
        pins: &[(SpaceId, String)],
        app: &str,
        confirmed: bool,
        at: Timestamp,
    ) -> Vec<Change> {
        let mut out = Vec::new();
        for draft in drafts {
            let pin = pins
                .iter()
                .find(|(note, _)| *note == draft.note)
                .map(|(_, file)| file.clone());
            let (what, summary, lines) = draft.describe();
            out.push(Change {
                id: self.next,
                at,
                app: app.to_owned(),
                note: draft.note,
                path: draft.path(),
                what,
                summary,
                lines,
                after: draft.after.clone(),
                made: draft.was.is_none() && pin.is_none(),
                was_trashed: draft.was_trashed,
                pin,
                confirmed,
                undone: false,
                folder: None,
            });
            self.next += 1;
        }
        if !out.is_empty() {
            self.list.extend(out.iter().cloned());
            let over = self.list.len().saturating_sub(KEPT_MAX);
            self.list.drain(..over);
            self.save();
        }
        self.prune_pins();
        out
    }

    /// Marks change `id` undone.
    pub fn undone(&mut self, id: u64) {
        if let Some(change) = self.list.iter_mut().find(|c| c.id == id) {
            change.undone = true;
            self.save();
        }
    }

    /// A one-use token for the crucial change whose hash is `hash`, asked
    /// for by `connection`, good for ten minutes from `now`.
    pub fn ask(&mut self, hash: String, connection: String, now: Timestamp) -> String {
        self.pending
            .retain(|_, p| p.until.as_millis() > now.as_millis());
        let token = super::settings::random_token()[..32].to_owned();
        self.pending.insert(
            token.clone(),
            Pending {
                hash,
                connection,
                until: Timestamp::from_millis(now.as_millis() + CONFIRM_FOR_MS),
            },
        );
        token
    }

    /// Whether token `token` may still confirm a change for `connection`:
    /// one Flumen gave it, unused, and less than ten minutes old. It stays.
    pub fn check(&self, token: &str, connection: &str, now: Timestamp) -> Result<(), Refused> {
        let pending = self.pending.get(token.trim()).ok_or(Refused::Unknown)?;
        if pending.until.as_millis() <= now.as_millis() {
            return Err(Refused::Expired);
        }
        if pending.connection != connection {
            return Err(Refused::OtherConnection);
        }
        Ok(())
    }

    /// Takes token `token` for the change whose hash is `hash`, by
    /// `connection`: it works once, within ten minutes, from the
    /// connection it was given to, for exactly that change.
    pub fn confirm(
        &mut self,
        token: &str,
        hash: &str,
        connection: &str,
        now: Timestamp,
    ) -> Result<(), Refused> {
        let pending = self.pending.remove(token.trim()).ok_or(Refused::Unknown)?;
        if pending.until.as_millis() <= now.as_millis() {
            return Err(Refused::Expired);
        }
        if pending.connection != connection {
            return Err(Refused::OtherConnection);
        }
        if pending.hash != hash {
            return Err(Refused::Different);
        }
        Ok(())
    }

    fn save(&mut self) {
        if let Some(why) = &self.unreadable {
            self.unsaved = Some(trf!(
                "Flumen couldn’t read {file} ({why}), so it doesn’t write over it",
                file = FILE,
                why = why
            ));
            return;
        }
        let value = json!({
            "version": 1,
            "changes": self.list.iter().map(change_json).collect::<Vec<_>>(),
        });
        let bytes = serde_json::to_vec(&value).unwrap_or_default();
        self.unsaved = flumen_store::write_atomic(&self.data_dir.join(FILE), &bytes)
            .err()
            .map(|e| {
                trf!(
                    "Flumen couldn’t save {file}: {error}",
                    file = FILE,
                    error = e
                )
            });
    }

    /// Deletes each pinned version no change in the list keeps. None go
    /// while a list that couldn't be read is kept aside, for up to
    /// [`KEEP_BAD_FOR`]: its pins may be the user's only way back. Past
    /// that they go as ever, and the log says so once.
    fn prune_pins(&self) {
        if !self.prune || self.unsaved.is_some() || self.bad_holds() {
            return;
        }
        let kept: BTreeSet<&str> = self.list.iter().filter_map(|c| c.pin.as_deref()).collect();
        let Ok(files) = std::fs::read_dir(self.pins_dir()) else {
            return;
        };
        for file in files.flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if !kept.contains(name.as_ref()) {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

impl Changes {
    /// Whether a kept-aside list holds the pins: it is there, and was kept
    /// aside less than [`KEEP_BAD_FOR`] ago.
    fn bad_holds(&self) -> bool {
        let bad = bad_file(&self.data_dir);
        let Ok(meta) = std::fs::metadata(&bad) else {
            return false;
        };
        let age = meta
            .modified()
            .ok()
            .and_then(|at| at.elapsed().ok())
            .unwrap_or_default();
        if age < KEEP_BAD_FOR {
            return true;
        }
        if !self
            .told_bad
            .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            eprintln!(
                "flumen: {} was kept aside over 30 days ago, so the versions only it named are removed",
                bad.display()
            );
        }
        false
    }
}

/// Where a list that wasn't one is kept aside.
fn bad_file(data_dir: &Path) -> PathBuf {
    data_dir.join(format!("{FILE}.bad"))
}

/// What a change did, its summary, and its lines, from the note as it
/// was (`was`) to as it is (`now`).
fn describe(
    was: Option<&Entry>,
    now: Option<&Entry>,
    trashed: bool,
) -> (String, String, Vec<(Side, String)>) {
    let text = |entry: Option<&Entry>| {
        entry
            .and_then(|e| e.body.text())
            .unwrap_or_default()
            .to_owned()
    };
    let all = line_diff(&text(was), &text(now));
    let added: Vec<&String> = all
        .iter()
        .filter(|(side, _)| *side == Side::Added)
        .map(|(_, l)| l)
        .collect();
    let removed: Vec<&String> = all
        .iter()
        .filter(|(side, _)| *side == Side::Removed)
        .map(|(_, l)| l)
        .collect();
    let lines = around_changes(&all);
    let lines_said = |n: usize| match n {
        1 => "1 line".to_owned(),
        n => format!("{n} lines"),
    };
    let what = match (was, now) {
        (None, Some(_)) => "made it, or brought it in".to_owned(),
        (Some(_), None) if trashed => "moved it to the Trash".to_owned(),
        (Some(_), None) => "moved it out".to_owned(),
        (Some(was), Some(now))
            if was.path() != now.path() && added.is_empty() && removed.is_empty() =>
        {
            format!("moved or renamed it from {}", was.path())
        }
        _ => match (added.len(), removed.len()) {
            (0, 0) => "changed how it reads".to_owned(),
            (a, 0) => format!("added {}", lines_said(a)),
            (0, r) => format!("removed {}", lines_said(r)),
            (a, r) => format!("changed {}", lines_said(a.max(r))),
        },
    };
    let quoted = |line: &str| {
        let line = line
            .trim()
            .trim_start_matches(['-', '*', '+', '#', '>'])
            .trim_start();
        let line = unsigned(
            line.strip_prefix("[ ]")
                .or_else(|| line.strip_prefix("[x]"))
                .or_else(|| line.strip_prefix("[X]"))
                .unwrap_or(line)
                .trim(),
        );
        let cut: String = line.chars().take(SUMMARY_MAX).collect();
        match cut.len() < line.len() {
            true => format!("\u{201c}{cut}\u{2026}\u{201d}"),
            false => format!("\u{201c}{cut}\u{201d}"),
        }
    };
    // A line added and one removed that read the same but for a checkbox
    // or a mark are one line changed, as a tick. A new line says most of
    // what a change is, so it goes first.
    let bare = |line: &str| {
        line.trim()
            .trim_start_matches(['-', '*', '+'])
            .trim_start()
            .trim_start_matches("[ ]")
            .trim_start_matches("[x]")
            .trim_start_matches("[X]")
            .replace(['*', '_', '~', '`'], "")
            .trim()
            .to_owned()
    };
    // A line without words (a blank one, a divider) says nothing alone.
    let worded = |line: &&&String| line.chars().any(char::is_alphanumeric);
    let removed: Vec<&String> = removed.iter().filter(worded).copied().collect();
    let removed_bare: Vec<String> = removed.iter().map(|l| bare(l)).collect();
    let (changed, new): (Vec<&String>, Vec<&String>) = added
        .iter()
        .filter(worded)
        .partition(|line| removed_bare.contains(&bare(line)));
    let gone = removed.len().saturating_sub(changed.len());
    let summary = match (new.first(), changed.first(), removed.first()) {
        (Some(line), _, _) => quoted(line),
        (None, Some(line), _) => format!("changed {}", quoted(line)),
        (None, None, Some(line)) => format!("removed {}", quoted(line)),
        (None, None, None) => what.clone(),
    };
    let count = new.len() + changed.len() + gone;
    let summary = match count {
        0 | 1 => summary,
        n => format!("{summary} and {} more", n - 1),
    };
    (what, summary, lines)
}

/// A line without the date and app Flumen signs a saved rule with, as
/// `(26 Nov 2026, Claude Code)`.
fn unsigned(line: &str) -> &str {
    match line
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" ("))
    {
        Some((rule, sign)) if sign.contains(", ") && sign.chars().any(|c| c.is_ascii_digit()) => {
            rule.trim_end()
        }
        _ => line,
    }
}

/// The changed lines of a diff with one line around each run, cut to
/// [`LINES_MAX`].
fn around_changes(all: &[(Side, String)]) -> Vec<(Side, String)> {
    let near = |ix: usize| {
        (ix.saturating_sub(1)..=(ix + 1).min(all.len().saturating_sub(1)))
            .any(|at| all[at].0 != Side::Same)
    };
    all.iter()
        .enumerate()
        .filter(|(ix, _)| near(*ix))
        .map(|(_, line)| line.clone())
        .take(LINES_MAX)
        .collect()
}

fn side_key(side: Side) -> &'static str {
    match side {
        Side::Same => " ",
        Side::Removed => "-",
        Side::Added => "+",
    }
}

fn change_json(change: &Change) -> Value {
    json!({
        "id": change.id,
        "at": change.at.as_millis(),
        "app": change.app,
        "note": change.note.to_string(),
        "path": change.path,
        "what": change.what,
        "summary": change.summary,
        "lines": change.lines.iter().map(|(side, line)| format!("{}{line}", side_key(*side))).collect::<Vec<_>>(),
        "after": change.after,
        "pin": change.pin,
        "made": change.made,
        "was_trashed": change.was_trashed,
        "confirmed": change.confirmed,
        "undone": change.undone,
        "folder": change.folder.as_ref().map(folder_edit_json),
    })
}

fn folder_edit_json(edit: &FolderEdit) -> Value {
    let place = |place: &FolderPlace| {
        json!({
            "parent": place.parent.map(|p| p.to_string()),
            "name": place.name,
            "shared": place.shared,
        })
    };
    json!({
        "id": edit.folder.to_string(),
        "kind": match edit.kind {
            FolderEditKind::Moved => "moved",
            FolderEditKind::Renamed => "renamed",
            FolderEditKind::Removed => "removed",
        },
        "before": place(&edit.before),
        "after": place(&edit.after),
    })
}

fn folder_edit_from_json(value: &Value) -> Option<FolderEdit> {
    let place = |value: &Value| -> Option<FolderPlace> {
        Some(FolderPlace {
            parent: match &value["parent"] {
                Value::Null => None,
                parent => Some(FolderId::parse_str(parent.as_str()?)?),
            },
            name: value["name"].as_str()?.to_owned(),
            shared: value["shared"].as_bool().unwrap_or(false),
        })
    };
    Some(FolderEdit {
        folder: FolderId::parse_str(value["id"].as_str()?)?,
        kind: match value["kind"].as_str()? {
            "moved" => FolderEditKind::Moved,
            "renamed" => FolderEditKind::Renamed,
            "removed" => FolderEditKind::Removed,
            _ => return None,
        },
        before: place(&value["before"])?,
        after: place(&value["after"])?,
    })
}

fn change_from_json(value: &Value) -> Option<Change> {
    let text = |key: &str| value[key].as_str().map(str::to_owned);
    Some(Change {
        id: value["id"].as_u64()?,
        at: Timestamp::from_millis(value["at"].as_i64()?),
        app: text("app")?,
        note: SpaceId::parse_str(value["note"].as_str()?)?,
        path: text("path")?,
        what: text("what")?,
        summary: text("summary")?,
        lines: value["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|line| {
                let side = match line.chars().next() {
                    Some('+') => Side::Added,
                    Some('-') => Side::Removed,
                    _ => Side::Same,
                };
                (side, line.get(1..).unwrap_or_default().to_owned())
            })
            .collect(),
        after: text("after")?,
        // A pin is only ever a file name `pin_versions` gave: anything else,
        // from a damaged or restored list, is no pin, never a path to read.
        pin: text("pin").filter(|name| flumen_store::is_pin_file_name(name)),
        made: value["made"].as_bool().unwrap_or(false),
        was_trashed: value["was_trashed"].as_bool().unwrap_or(false),
        confirmed: value["confirmed"].as_bool().unwrap_or(false),
        undone: value["undone"].as_bool().unwrap_or(false),
        folder: match &value["folder"] {
            Value::Null => None,
            folder => Some(folder_edit_from_json(folder)?),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_in_a_loaded_list_is_only_ever_a_pin_file_name() {
        let dir = std::env::temp_dir().join(format!("flumen-changes-pins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let note = "0193f0a4-7c11-7d2e-9f00-0123456789ab";
        let good = format!("{note}-0123456789abcdef.version");
        let pins = [
            good.as_str(),
            "../../outside.version",
            r"..\outside.version",
            r"C:\Windows\win.ini",
            "CON.version",
            "urn:uuid:0193f0a4-7c11-7d2e-9f00-0123456789ab-0123456789abcdef.version",
            "0193f0a4-7c11-7d2e-9f00-0123456789ab-0123456789ABCDEF.version",
        ];
        let changes: Vec<Value> = pins
            .iter()
            .enumerate()
            .map(|(n, pin)| {
                json!({
                    "id": n + 1, "at": 1, "app": "claude", "note": note, "path": "Notes/A",
                    "what": "edited", "summary": "s", "lines": [], "after": "h", "pin": pin,
                })
            })
            .collect();
        std::fs::write(dir.join(FILE), json!({ "changes": changes }).to_string()).unwrap();
        let loaded = Changes::load(&dir);
        assert_eq!(
            loaded.list().count(),
            pins.len(),
            "every change still loads"
        );
        let kept: Vec<Option<&str>> = (1..=pins.len() as u64)
            .map(|id| loaded.get(id).unwrap().pin.as_deref())
            .collect();
        assert_eq!(kept[0], Some(good.as_str()));
        assert!(kept[1..].iter().all(Option::is_none), "{kept:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn now(ms: i64) -> Timestamp {
        Timestamp::from_millis(ms)
    }

    #[test]
    fn a_token_works_once_in_time_from_its_connection_for_its_change() {
        let dir = std::env::temp_dir().join(format!("flumen-changes-{}", std::process::id()));
        let mut changes = Changes::load(&dir);
        let token = changes.ask("h1".into(), "claude".into(), now(0));
        assert_eq!(
            changes.confirm(&token, "h1", "codex", now(1)),
            Err(Refused::OtherConnection)
        );
        let token = changes.ask("h1".into(), "claude".into(), now(0));
        assert_eq!(
            changes.confirm(&token, "h2", "claude", now(1)),
            Err(Refused::Different)
        );
        let token = changes.ask("h1".into(), "claude".into(), now(0));
        assert_eq!(
            changes.confirm(&token, "h1", "claude", now(CONFIRM_FOR_MS)),
            Err(Refused::Expired)
        );
        let token = changes.ask("h1".into(), "claude".into(), now(0));
        assert_eq!(changes.confirm(&token, "h1", "claude", now(1)), Ok(()));
        assert_eq!(
            changes.confirm(&token, "h1", "claude", now(2)),
            Err(Refused::Unknown)
        );
        assert_eq!(
            changes.confirm("made-up", "h1", "claude", now(2)),
            Err(Refused::Unknown)
        );
    }

    #[test]
    fn a_list_that_cant_be_read_is_kept_aside_and_its_pins_stay() {
        let dir = std::env::temp_dir().join(format!("flumen-changes-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), b"{ not json").unwrap();
        let changes = Changes::load(&dir);
        std::fs::create_dir_all(changes.pins_dir()).unwrap();
        let pin = changes.pins_dir().join("7.pin");
        std::fs::write(&pin, b"the note as it was").unwrap();
        assert_eq!(changes.list().count(), 0);
        assert!(!dir.join(FILE).exists(), "the bad list is moved");
        assert_eq!(
            std::fs::read(dir.join(format!("{FILE}.bad"))).unwrap(),
            b"{ not json"
        );
        changes.prune_pins();
        assert!(pin.exists(), "a pin may be the user's only way back");
        // The next change saves a new list; Flumen starts again and loads
        // it: the kept-aside list's pins still stay.
        drop(changes);
        std::fs::write(dir.join(FILE), br#"{"version": 1, "changes": []}"#).unwrap();
        let changes = Changes::load(&dir);
        assert!(changes.prune, "this list loaded");
        changes.prune_pins();
        assert!(pin.exists(), "after a restart too");
        // Past 30 days after it was kept aside, pins no change keeps go,
        // and the log says so once.
        let month_ago = std::time::SystemTime::now() - KEEP_BAD_FOR;
        std::fs::File::options()
            .write(true)
            .open(dir.join(format!("{FILE}.bad")))
            .unwrap()
            .set_modified(month_ago)
            .unwrap();
        changes.prune_pins();
        assert!(!pin.exists());
        assert!(changes.told_bad.load(std::sync::atomic::Ordering::Relaxed));
        // Once the user takes the kept-aside list away, they go too.
        std::fs::write(&pin, b"the note as it was").unwrap();
        std::fs::remove_file(dir.join(format!("{FILE}.bad"))).unwrap();
        changes.prune_pins();
        assert!(!pin.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_list_that_cant_be_read_is_never_written_over() {
        let dir =
            std::env::temp_dir().join(format!("flumen-changes-locked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // A folder where the list should be: reading it fails, as a file
        // another program holds does.
        std::fs::create_dir_all(dir.join(FILE).join("inside")).unwrap();
        let mut changes = Changes::load(&dir);
        assert!(changes.unreadable.is_some());
        changes.save();
        assert!(
            changes
                .unsaved()
                .is_some_and(|why| why.contains("doesn’t write over it")),
            "{:?}",
            changes.unsaved()
        );
        assert!(dir.join(FILE).join("inside").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod summary_tests {
    use super::*;
    use crate::mcp::shared::{Body, Place};

    fn entry(markdown: &str) -> Entry {
        Entry {
            place: Place::Always,
            title: "Index".into(),
            body: Body::Markdown(markdown.into()),
            own: None,
            home: String::new(),
        }
    }

    fn summary(before: &str, after: &str) -> String {
        describe(Some(&entry(before)), Some(&entry(after)), false).1
    }

    #[test]
    fn a_receipt_names_a_new_line_first_and_counts_the_rest() {
        // A tick and a new line: the new line says what happened.
        assert_eq!(
            summary("- [ ] Ship", "- [x] Ship\n- [ ] Tell the team"),
            "\u{201c}Tell the team\u{201d} and 1 more"
        );
        // Only a tick: it says so.
        assert_eq!(
            summary("- [ ] Ship", "- [x] Ship"),
            "changed \u{201c}Ship\u{201d}"
        );
        // Three new lines: one shown, two more.
        assert_eq!(
            summary("- A", "- A\n- B\n- C\n- D"),
            "\u{201c}B\u{201d} and 2 more"
        );
        // One removed.
        assert_eq!(summary("- A\n- B", "- A"), "removed \u{201c}B\u{201d}");
    }

    #[test]
    fn a_receipt_quotes_the_first_line_with_words() {
        // A blank line and a heading's marks are passed over, and lines
        // without words aren't counted.
        assert_eq!(
            summary("- A", "- A\n\n## Plan\n\n- Ship\n\n---"),
            "\u{201c}Plan\u{201d} and 1 more"
        );
        assert_eq!(summary("", "\n> Ship it"), "\u{201c}Ship it\u{201d}");
        assert_eq!(summary("# Old\n- A", "- A"), "removed \u{201c}Old\u{201d}");
    }
}
