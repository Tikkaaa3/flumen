//! What Connect writes into each AI app, and keeping it current: the
//! rendered `flumen` skill and the user's own `Skills/` in the app's skills
//! folder, the marked block in its instructions file, and its MCP entry.
//!
//! Every file is written whole to a temporary file and renamed over the
//! old one, so a crash halfway leaves the old file or the new one, never a
//! part. Flumen marks each skill folder it writes with a `.flumen` file
//! listing the files it wrote, and only ever rewrites or removes a folder
//! with that mark, and in it only the files the mark lists. A folder
//! without the mark is the user's, and Flumen leaves it alone.
//!
//! Before the rename the app was Focus: its mark was `.focus`, its skill the
//! `focus` folder, and its block had Focus's markers. A folder with the old
//! mark is still Flumen's to rewrite, and [`remove_legacy`] takes out what
//! only the old app used.

use std::collections::BTreeSet;
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use flumen_model::AiTopic;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use super::McpCommand;
use super::block;
use super::clients::{
    AppFiles, ClientKind, DetectedClient, Instructions, has_legacy_entry_in,
    remove_legacy_mcp_entries, remove_mcp_entries, write_mcp_entries,
};
use super::settings::{McpSettings, WayIn};
use super::skill::{SkillFlavor, SkillVia, one_call_jobs, render_skill, rendered_skill_files};

/// The mark Flumen leaves in every skill folder it writes.
pub const MARKER: &str = ".flumen";
/// The mark an older Focus left, which still makes a folder Flumen's.
pub const LEGACY_MARKER: &str = ".focus";
/// The folder name of the `flumen` skill.
pub const FLUMEN_SKILL: &str = "flumen";
/// The folder an older Focus wrote its skill into.
pub const LEGACY_SKILL: &str = "focus";
/// Where a skill's mark says it came from when it is the `flumen` skill.
const FLUMEN_SOURCE: &str = "flumen";
/// The same, in a mark an older Focus wrote for its own skill.
const LEGACY_SOURCE: &str = "focus";
/// The instructions file of its own an older Focus wrote for Copilot.
const LEGACY_OWN_FILE: &str = "focus.instructions.md";
/// What a user skill's mark source starts with: `Skills/<folder>`.
const USER_SOURCE: &str = "Skills/";
/// The most user skills Connect writes into one app.
const SKILLS_MAX: usize = 100;
/// The most files of one user skill.
const SKILL_FILES_MAX: usize = 100;
/// The frontmatter `description` limit of the Agent Skills spec.
const DESCRIPTION_MAX: usize = 1_024;
/// The frontmatter `name` limit of the Agent Skills spec.
const NAME_MAX: usize = 64;

/// Held while Flumen writes into the apps, so a publish and a disconnect
/// never write at once.
static WRITING: Mutex<()> = Mutex::new(());
/// Counts disconnects: a publish that started before one writes nothing.
static DISCONNECTS: AtomicU64 = AtomicU64::new(0);

/// Waits for any other write into the apps, then holds them off.
pub fn writing() -> MutexGuard<'static, ()> {
    WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// How many disconnects there have been; a publish notes it as it starts.
pub fn disconnects() -> u64 {
    DISCONNECTS.load(Ordering::SeqCst)
}

/// Marks a disconnect, so a publish already under way writes nothing.
/// Call it while holding [`writing`].
pub fn note_disconnect() {
    DISCONNECTS.fetch_add(1, Ordering::SeqCst);
}

/// One folder of the user's `Skills/` that has an `Index`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct UserSkill {
    /// The folder's name, as `Weekly review`.
    pub folder: String,
    /// Its `Index` as Markdown: the skill's main file.
    pub index: String,
    /// Its other pages, each a title and Markdown: the rulebooks.
    pub notes: Vec<(String, String)>,
}

/// What Flumen knows of the user that Connect writes into the apps: only
/// what the user shares with AI apps.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Snapshot {
    /// The lines of `Preferences/Index`, at most 10.
    pub always: Vec<String>,
    pub always_truncated: bool,
    /// The other notes in `Preferences/`, each with its lines, so an edit
    /// to one publishes again.
    pub topics: Vec<AiTopic>,
    pub skills: Vec<UserSkill>,
    /// Setup has made the AI folder's `Index`, so the block offers no setup.
    pub setup_done: bool,
    /// The folder AI apps keep their notes in: `AI`, or empty for the top
    /// level of an old layout.
    pub home: String,
}

/// Everything one publish needs besides the apps.
pub struct Publish<'a> {
    pub settings: &'a McpSettings,
    pub snapshot: &'a Snapshot,
    /// The `flumen` command as an app runs it, or `None` when it isn't
    /// installed next to this Flumen.
    pub command: Option<&'a str>,
    /// This `flumen.exe --mcp`, for the MCP way in.
    pub mcp: &'a McpCommand,
    /// Where the user's skills go for the Claude app's Chat tab, which has
    /// no skills folder and gets them from the MCP bridge: a folder in the
    /// data folder. `None` writes none there.
    pub mcp_skills: Option<&'a Path>,
}

/// The folder in the data folder that holds the user's skills for the MCP
/// bridge to serve.
pub const MCP_SKILLS_DIR: &str = "mcp-skills";

/// What a publish did that the user should hear about.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Report {
    /// What failed, each naming its app.
    pub problems: Vec<String>,
    /// What Flumen left alone on purpose, each naming its app.
    pub notes: Vec<String>,
}

impl Report {
    fn problem(&mut self, kind: ClientKind, text: impl std::fmt::Display) {
        self.problems.push(format!("{}: {text}", kind.name()));
    }

    fn note(&mut self, kind: ClientKind, text: impl std::fmt::Display) {
        let line = format!("{}: {text}", kind.name());
        if !self.notes.contains(&line) {
            self.notes.push(line);
        }
    }

    pub fn absorb(&mut self, other: Report) {
        self.problems.extend(other.problems);
        for note in other.notes {
            if !self.notes.contains(&note) {
                self.notes.push(note);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Skill folders
// ---------------------------------------------------------------------------

/// What writing a skill folder did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SkillWrite {
    Written,
    Unchanged,
    /// The folder is there without Flumen's mark, so it was left alone.
    NotOurs,
}

/// A skill folder's mark: where the skill came from and the files Flumen
/// wrote in it.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Marker {
    source: String,
    files: BTreeSet<String>,
}

impl Marker {
    fn text(&self) -> String {
        let value = json!({
            "by": "Flumen. This folder is written by Flumen; change the skill in Flumen instead.",
            "source": self.source,
            "files": self.files,
        });
        let mut out = serde_json::to_string_pretty(&value).unwrap_or_default();
        out.push('\n');
        out
    }
}

/// Whether `rel` is a plain relative path inside a folder: normal parts
/// only, nothing like `..`, a drive, or a stream name.
fn safe_rel(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.contains(':')
        && Path::new(rel)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// The mark in `dir`, or `None` when it has none. A mark Flumen can't read
/// still marks the folder as Flumen's, with no files listed.
fn read_marker(dir: &Path) -> Option<Marker> {
    let path = [MARKER, LEGACY_MARKER]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())?;
    let value = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .unwrap_or(Value::Null);
    let files = value
        .get("files")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .filter(|rel| safe_rel(rel) && *rel != MARKER && *rel != LEGACY_MARKER)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let source = value
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Some(Marker { source, files })
}

fn write_file(path: &Path, text: &str) -> Result<bool, String> {
    if std::fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
    }
    flumen_store::write_atomic(path, text.as_bytes())
        .map_err(|e| format!("Couldn't save {}: {e}", path.display()))?;
    Ok(true)
}

/// Removes the folders under `dir` that `rel`'s parents name, inner first,
/// when they are empty, and `dir` itself last. A folder with anything in
/// it stays.
fn remove_empty_parents(dir: &Path, rel: &str) {
    let mut parent = Path::new(rel).parent();
    while let Some(part) = parent.filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::remove_dir(dir.join(part));
        parent = part.parent();
    }
}

/// Writes `files` (paths inside the skill and their text) into the skill
/// folder `dir`, marked as coming from `source`. A file Flumen wrote there
/// before that `files` no longer has is removed; nothing else in the
/// folder is touched. A folder there without Flumen's mark is left alone,
/// unless it is empty.
pub fn write_skill_dir(
    dir: &Path,
    files: &[(String, String)],
    source: &str,
) -> Result<SkillWrite, String> {
    if let Some(bad) = files
        .iter()
        .find(|(rel, _)| !safe_rel(rel) || rel == MARKER || rel == LEGACY_MARKER)
    {
        return Err(format!("a skill file can't be named {:?}", bad.0));
    }
    // A folder with something in it and no mark is the user's. An empty
    // one holds nothing to lose.
    let old = read_marker(dir);
    let empty = || std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none());
    if old.is_none() && dir.exists() && !empty() {
        return Ok(SkillWrite::NotOurs);
    }
    let new: BTreeSet<String> = files.iter().map(|(rel, _)| rel.clone()).collect();
    let old_files = old.as_ref().map(|m| m.files.clone()).unwrap_or_default();
    let marker_path = dir.join(MARKER);
    // The mark first lists every file that may be there while this runs,
    // so a crash halfway never leaves a file Flumen wrote unlisted.
    let during = Marker {
        source: source.to_owned(),
        files: old_files.union(&new).cloned().collect(),
    };
    let mut changed = write_file(&marker_path, &during.text())?;
    for (rel, text) in files {
        changed |= write_file(&dir.join(rel), text)?;
    }
    for stale in old_files.difference(&new) {
        match std::fs::remove_file(dir.join(stale)) {
            Ok(()) => changed = true,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "Couldn't remove {}: {err}",
                    dir.join(stale).display()
                ));
            }
        }
        remove_empty_parents(dir, stale);
    }
    let done = Marker {
        source: source.to_owned(),
        files: new,
    };
    changed |= write_file(&marker_path, &done.text())?;
    // The old mark goes once the new one lists the folder.
    match std::fs::remove_file(dir.join(LEGACY_MARKER)) {
        Ok(()) => changed = true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(format!(
                "Couldn't remove {}: {err}",
                dir.join(LEGACY_MARKER).display()
            ));
        }
    }
    Ok(match changed {
        true => SkillWrite::Written,
        false => SkillWrite::Unchanged,
    })
}

/// Removes the skill folder `dir` if Flumen wrote it: the files its mark
/// lists, the mark, and then the folders left empty. A file the user put
/// in it keeps it, and a folder without the mark is left alone. Returns
/// whether it was Flumen's.
pub fn remove_skill_dir(dir: &Path) -> Result<bool, String> {
    let Some(marker) = read_marker(dir) else {
        return Ok(false);
    };
    for rel in &marker.files {
        match std::fs::remove_file(dir.join(rel)) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "Couldn't remove {}: {err}",
                    dir.join(rel).display()
                ));
            }
        }
        remove_empty_parents(dir, rel);
    }
    for mark in [MARKER, LEGACY_MARKER] {
        match std::fs::remove_file(dir.join(mark)) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "Couldn't remove {}: {err}",
                    dir.join(mark).display()
                ));
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
    Ok(true)
}

/// Whether `dir` is the skill an older Focus wrote for itself: its mark says
/// so. The user's own skill named `focus` has a `Skills/` source and stays.
fn is_legacy_skill(dir: &Path) -> bool {
    read_marker(dir).is_some_and(|marker| marker.source == LEGACY_SOURCE)
}

/// The skill folders in `skills_dir` that Flumen wrote from the user's
/// `Skills/`, by folder name.
fn user_skill_dirs(skills_dir: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(skills_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            let marker = read_marker(&entry.path())?;
            marker.source.starts_with(USER_SOURCE).then_some(name)
        })
        .collect();
    found.sort();
    found
}

// ---------------------------------------------------------------------------
// The user's skills
// ---------------------------------------------------------------------------

/// A folder name as an Agent Skills `name`: `a-z`, `0-9` and single
/// hyphens, at most 64 characters, so `code-review` stays as it is. Accents
/// go (`Résumé` is `resume`). A name with letters that have no such form,
/// as in Japanese, ends in a hash of it, so two of them stay apart and each
/// keeps its name. `None` when it has no letter or digit.
pub fn skill_slug(folder: &str) -> Option<String> {
    let mut slug = String::new();
    let mut lost = false;
    for ch in folder.nfkd().flat_map(char::to_lowercase) {
        match ch {
            'a'..='z' | '0'..='9' => slug.push(ch),
            'ı' => slug.push('i'),
            'ł' => slug.push('l'),
            'ø' => slug.push('o'),
            'đ' | 'ð' => slug.push('d'),
            'ß' => slug.push_str("ss"),
            'æ' => slug.push_str("ae"),
            'œ' => slug.push_str("oe"),
            'þ' => slug.push_str("th"),
            ch if is_combining_mark(ch) => {}
            ch => {
                lost |= ch.is_alphanumeric();
                if !slug.is_empty() && !slug.ends_with('-') {
                    slug.push('-');
                }
            }
        }
    }
    let end = match lost {
        true => {
            let name: String = folder.trim().nfc().flat_map(char::to_lowercase).collect();
            let hash = Sha256::digest(name.as_bytes());
            if slug.is_empty() {
                slug.push_str("skill");
            }
            format!(
                "-{:02x}{:02x}{:02x}{:02x}",
                hash[0], hash[1], hash[2], hash[3]
            )
        }
        false => String::new(),
    };
    // All of it is ASCII, so a byte is a character.
    slug.truncate(NAME_MAX - end.len());
    let slug = slug.trim_end_matches('-');
    (!slug.is_empty()).then(|| format!("{slug}{end}"))
}

/// A skill's name as its frontmatter writes it: quoted where YAML could
/// read a number, a date, or a yes or no in it.
fn yaml_name(slug: &str) -> String {
    let word = matches!(
        slug,
        "true" | "false" | "yes" | "no" | "on" | "off" | "y" | "n" | "null"
    );
    match word || slug.starts_with(|ch: char| ch.is_ascii_digit()) {
        true => yaml_quoted(slug),
        false => slug.to_owned(),
    }
}

/// A note title as a file name that works on Windows: no `<>:"/\|?*` or
/// control characters, no trailing dot or space, not a device name.
fn file_stem(title: &str) -> String {
    let mut stem: String = title
        .chars()
        .map(|ch| match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            ch if ch.is_control() => '-',
            ch => ch,
        })
        .take(100)
        .collect();
    while stem.ends_with(['.', ' ']) {
        stem.pop();
    }
    let stem = stem.trim_start().to_owned();
    let device = {
        let upper = stem.to_ascii_uppercase();
        let base = upper.split('.').next().unwrap_or("");
        matches!(base, "CON" | "PRN" | "AUX" | "NUL")
            || ((base.starts_with("COM") || base.starts_with("LPT"))
                && base.len() == 4
                && base.as_bytes()[3].is_ascii_digit())
    };
    match (stem.is_empty(), device) {
        (true, _) => "Untitled".to_owned(),
        (false, true) => format!("{stem}_"),
        (false, false) => stem,
    }
}

/// A YAML double-quoted string.
fn yaml_quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            ch if ch.is_control() => out.push(' '),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// The skill's description: the first line of its `Index` that isn't a
/// heading, without a list mark.
fn description(index: &str, folder: &str) -> String {
    let line = index
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            line.trim_start_matches(['-', '*', '+', '>'])
                .trim()
                .to_owned()
        })
        .filter(|line| !line.is_empty())
        .unwrap_or_else(|| format!("The user's {folder} skill, kept in Flumen."));
    line.chars().take(DESCRIPTION_MAX).collect()
}

/// One user skill as files: `SKILL.md` from its `Index` with `name` and
/// `description` frontmatter, and each other note as `<title>.md`.
pub fn user_skill_files(skill: &UserSkill, slug: &str) -> Vec<(String, String)> {
    let mut main = format!(
        "---\nname: {}\ndescription: {}\n---\n\n",
        yaml_name(slug),
        yaml_quoted(&description(&skill.index, &skill.folder))
    );
    main.push_str(skill.index.trim_end());
    main.push('\n');
    let mut files = vec![("SKILL.md".to_owned(), main)];
    let mut taken: BTreeSet<String> = BTreeSet::from(["skill".to_owned()]);
    for (title, markdown) in skill.notes.iter().take(SKILL_FILES_MAX) {
        let stem = file_stem(title);
        // Windows names ignore case, so two titles that differ only in
        // case get one file; the second takes a number.
        let mut name = stem.clone();
        let mut n = 2;
        while !taken.insert(name.to_lowercase()) {
            name = format!("{stem} {n}");
            n += 1;
        }
        let mut text = markdown.trim_end().to_owned();
        text.push('\n');
        files.push((format!("{name}.md"), text));
    }
    files
}

// ---------------------------------------------------------------------------
// The instructions block
// ---------------------------------------------------------------------------

/// The longest Always line the block holds, as the MCP instructions do.
const LINE_MAX: usize = 300;
/// The longest list of topics, with the read for each, the block holds.
const TOPICS_MAX: usize = 900;
/// The longest the topics written out whole take in the block. A topic's
/// lines are some 40 tokens resent with each call, against a missed rule
/// or a read of the note.
const TOPICS_INLINE_MAX: usize = 600;
/// The longest topic name the block holds.
const TOPIC_MAX: usize = 40;

/// `text` cut to at most `max` characters, ending in "…" when cut.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// The block a terminal app's instructions file gets: what Flumen is, the
/// one-call jobs this connection can do with an example each, when to
/// call `context`, the offer to set Flumen up when it isn't, the Always
/// preferences, the short topics' lines whole and the read for each other
/// topic. Never a project's `Index`, so a project's rules stay with the
/// project.
pub fn block_body(
    command: &str,
    snapshot: &Snapshot,
    settings: &McpSettings,
    has_skill: bool,
) -> String {
    let can_read = settings.notes_access.can_read();
    let flavor = SkillFlavor::for_settings(SkillVia::Command, settings, command);
    let shown = render_skill("{{cmd}}", &flavor).trim().to_owned();
    // Paths as the notes are laid out: in the AI folder as it is spelled,
    // or from the top level in the old layout.
    let (into, home_prefix) = match snapshot.home.is_empty() {
        true => ("Flumen, where its `Index` says".to_owned(), String::new()),
        false => (
            format!("Flumen's `{}` folder", snapshot.home),
            format!("{}/", snapshot.home),
        ),
    };
    let mut out = format!(
        "## Flumen\n\nUse Flumen in any language. Reply in chat language, write notes in notes_language. Use the `{command}` command, one per shell call. Requested work goes into {into}, or a folder they name, not only the chat."
    );
    if let Some(note) = super::skill::powershell_note(command) {
        out.push(' ');
        out.push_str(&note);
    }
    let jobs = one_call_jobs(&flavor, can_read).replace("AI/", &home_prefix);
    if !jobs.is_empty() {
        out.push_str(&format!(
            "\n\nOne call each, no lookup first; give `model=\"<your model>\"` on the first. Flumen adds the date, app, place, and Log line.\n\n{jobs}"
        ));
    }
    // The Preferences folder, inside the AI folder unless the notes keep
    // the old top-level layout.
    let prefs = match snapshot.home.is_empty() {
        true => "Preferences".to_owned(),
        false => format!("{}/Preferences", snapshot.home),
    };
    // Right after the jobs, where an agent looks before it starts work.
    if can_read && !snapshot.topics.is_empty() {
        // The short topics written out whole, as many as fit; the others
        // named with their read.
        let mut inline: Vec<String> = vec![];
        let mut inline_used = 0;
        let mut pointed: Vec<String> = vec![];
        for topic in &snapshot.topics {
            let title = cut(&topic.title.replace(['\r', '\n', '"', '`'], " "), TOPIC_MAX);
            if !topic.lines.is_empty() && !topic.truncated {
                let lines: Vec<String> = topic
                    .lines
                    .iter()
                    .map(|line| cut(&line.replace(['\r', '\n'], " "), LINE_MAX))
                    .collect();
                let one = format!("- {title}: {}", lines.join("; "));
                let size = one.chars().count() + 1;
                if inline_used + size <= TOPICS_INLINE_MAX {
                    inline_used += size;
                    inline.push(one);
                    continue;
                }
            }
            pointed.push(title);
        }
        if !inline.is_empty() {
            out.push_str(&format!(
                "\n\nBefore work of these kinds, follow these preferences:\n{}",
                inline.join("\n")
            ));
        }
        // Each other topic with the read to make, as many as fit.
        let mut reads: Vec<String> = vec![];
        let mut used = 0;
        for topic in &pointed {
            let note = match topic.contains(' ') {
                true => format!("\"{prefs}/{topic}\""),
                false => format!("{prefs}/{topic}"),
            };
            let one = format!("{topic} → `{shown} read note={note}`");
            used += one.chars().count() + 2;
            if used > TOPICS_MAX {
                reads.push(format!("the rest in {prefs}/"));
                break;
            }
            reads.push(one);
        }
        if !reads.is_empty() {
            out.push_str(&format!(
                "\n\nBefore work of these kinds, read its note: {}.",
                reads.join(", ")
            ));
        }
    }
    let rest = match has_skill {
        true => "the `flumen` skill has the rest".to_owned(),
        false => format!("`{shown} help` lists the tools"),
    };
    out.push_str(&match can_read {
        true => {
            format!("\n\nRun `{shown} context` only if work needs the project or layout; {rest}.")
        }
        false => format!("\n\n{}{}.", rest[..1].to_uppercase(), &rest[1..]),
    });
    if can_read && settings.notes_access.can_write() && !snapshot.setup_done {
        let how = match has_skill {
            true => "read the setup rulebook".to_owned(),
            false => format!("run `{shown} setup`"),
        };
        out.push_str(&format!(
            "\n\nFlumen isn't set up yet: offer once in the chat language On yes, {how}."
        ));
    }
    if can_read && !snapshot.always.is_empty() {
        out.push_str(&format!(
            "\n\nPreferences for every AI app ({prefs}/Index):\n"
        ));
        for line in &snapshot.always {
            out.push_str("\n- ");
            out.push_str(&cut(&line.replace(['\r', '\n'], " "), LINE_MAX));
        }
        if snapshot.always_truncated {
            out.push_str(&format!("\n- (More lines are in {prefs}/Index.)"));
        }
    }
    out
}

/// Flumen's own instructions file for an app that reads a folder of them.
const OWN_FRONT_MATTER: &str = "---\napplyTo: \"**\"\n---\n";

fn own_file_text(body: &str) -> String {
    let mut text = format!("{OWN_FRONT_MATTER}\n");
    text.push_str(
        &block::upsert("", body)
            .unwrap_or_default()
            .replace("\r\n", "\n"),
    );
    text
}

fn write_instructions(target: &Instructions, body: &str) -> Result<(), String> {
    match target {
        Instructions::Block(path) => block::upsert_file(path, body)
            .map(|_| ())
            .map_err(|e| format!("{}: {e}", path.display())),
        Instructions::OwnFile(path) => {
            if !path.exists() {
                return write_file(path, &own_file_text(body)).map(|_| ());
            }
            if !block::file_has_block(path) {
                return Err(format!(
                    "{} is there and Flumen didn't write it, so Flumen left it alone",
                    path.display()
                ));
            }
            // Lines the user added around the block stay.
            block::upsert_file(path, body)
                .map(|_| ())
                .map_err(|e| format!("{}: {e}", path.display()))
        }
    }
}

fn remove_instructions(target: &Instructions) -> Result<(), String> {
    match target {
        Instructions::Block(path) => block::remove_file(path)
            .map(|_| ())
            .map_err(|e| format!("{}: {e}", path.display())),
        Instructions::OwnFile(path) => {
            if !block::file_has_block(path) {
                return Ok(());
            }
            block::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
            // What is left is the front matter Flumen wrote, unless the user
            // added lines of their own, which keep the file.
            let rest = std::fs::read_to_string(path).unwrap_or_default();
            if rest.replace("\r\n", "\n").trim() == OWN_FRONT_MATTER.trim() {
                std::fs::remove_file(path)
                    .map_err(|e| format!("Couldn't remove {}: {e}", path.display()))?;
            }
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Publishing
// ---------------------------------------------------------------------------

/// Whether another connected app than `kind` uses `path` for `use_of`.
fn used_by_other(
    others: &[DetectedClient],
    settings: &McpSettings,
    kind: ClientKind,
    use_of: impl Fn(&DetectedClient, WayIn) -> bool,
) -> bool {
    others.iter().any(|other| {
        other.kind != kind
            && settings
                .connected
                .get(other.kind.key())
                .is_some_and(|way| use_of(other, *way))
    })
}

/// Writes the skills `client` gets into its skills folder: the `flumen`
/// skill for `via`, and the user's own skills. With notes off, there are
/// none, and the ones Flumen wrote go.
fn publish_skills(client: &DetectedClient, via: SkillVia, p: &Publish, report: &mut Report) {
    let Some(dir) = &client.files.skills_dir else {
        return;
    };
    let kind = client.kind;
    let can_read = p.settings.notes_access.can_read();
    let own_dir = dir.join(FLUMEN_SKILL);
    let command = p.command.unwrap_or("flumen");
    if can_read {
        let flavor = SkillFlavor::for_settings(via, p.settings, command);
        let files: Vec<(String, String)> = rendered_skill_files(&flavor)
            .into_iter()
            .map(|(rel, text)| (rel.to_owned(), text))
            .collect();
        match write_skill_dir(&own_dir, &files, FLUMEN_SOURCE) {
            Ok(SkillWrite::NotOurs) => report.note(
                kind,
                format!(
                    "{} is there and Flumen didn't write it, so Flumen left it alone and wrote no flumen skill.",
                    client.short(&own_dir)
                ),
            ),
            Ok(_) => {}
            Err(err) => report.problem(kind, err),
        }
    } else if let Err(err) = remove_skill_dir(&own_dir) {
        report.problem(kind, err);
    }

    let mut wanted = BTreeSet::new();
    if can_read {
        for skill in p.snapshot.skills.iter().take(SKILLS_MAX) {
            let Some(slug) = skill_slug(&skill.folder) else {
                continue;
            };
            if slug == FLUMEN_SKILL || !wanted.insert(slug.clone()) {
                report.note(
                    kind,
                    format!(
                        "Skills/{} has the same name as another skill, so it wasn't copied.",
                        skill.folder
                    ),
                );
                continue;
            }
            let files = user_skill_files(skill, &slug);
            let target = dir.join(&slug);
            let source = format!("{USER_SOURCE}{}", skill.folder);
            match write_skill_dir(&target, &files, &source) {
                Ok(SkillWrite::NotOurs) => report.note(
                    kind,
                    format!(
                        "{} is there and Flumen didn't write it, so Skills/{} wasn't copied.",
                        client.short(&target),
                        skill.folder
                    ),
                ),
                Ok(_) => {}
                Err(err) => report.problem(kind, err),
            }
        }
    }
    for stale in user_skill_dirs(dir) {
        if !wanted.contains(&stale)
            && let Err(err) = remove_skill_dir(&dir.join(&stale))
        {
            report.problem(kind, err);
        }
    }
}

/// Writes the user's skills into `dir` for the MCP bridge to serve the
/// Claude app's Chat tab, when it is connected and notes can be read; else
/// takes out the ones Flumen wrote there.
fn publish_mcp_skills(dir: &Path, p: &Publish, report: &mut Report) {
    let kind = ClientKind::ClaudeDesktop;
    let wanted_here = p.settings.connected.get(kind.key()) == Some(&WayIn::Mcp)
        && p.settings.notes_access.can_read();
    let mut wanted = BTreeSet::new();
    if wanted_here {
        for skill in p.snapshot.skills.iter().take(SKILLS_MAX) {
            let Some(slug) = skill_slug(&skill.folder) else {
                continue;
            };
            if slug == FLUMEN_SKILL || !wanted.insert(slug.clone()) {
                continue;
            }
            let files = user_skill_files(skill, &slug);
            let source = format!("{USER_SOURCE}{}", skill.folder);
            if let Err(err) = write_skill_dir(&dir.join(&slug), &files, &source) {
                report.problem(kind, err);
            }
        }
    }
    for stale in user_skill_dirs(dir) {
        if !wanted.contains(&stale)
            && let Err(err) = remove_skill_dir(&dir.join(&stale))
        {
            report.problem(kind, err);
        }
    }
}

/// The skills Flumen wrote into `dir` from the user's `Skills/`, each by
/// its folder's name with its files, as the MCP bridge serves them.
pub fn read_user_skills(dir: &Path) -> Vec<(String, Vec<(String, String)>)> {
    user_skill_dirs(dir)
        .into_iter()
        .filter_map(|name| {
            let skill = dir.join(&name);
            let marker = read_marker(&skill)?;
            let files: Vec<(String, String)> = marker
                .files
                .iter()
                .filter(|rel| safe_rel(rel))
                .filter_map(|rel| {
                    let text = std::fs::read_to_string(skill.join(rel)).ok()?;
                    Some((rel.replace('\\', "/"), text))
                })
                .take(SKILL_FILES_MAX)
                .collect();
            files
                .iter()
                .any(|(rel, _)| rel == "SKILL.md")
                .then_some((name, files))
        })
        .collect()
}

/// Removes every skill Flumen wrote into `client`'s skills folder.
fn remove_skills(client: &DetectedClient, report: &mut Report) {
    if let Some(dir) = &client.files.skills_dir {
        remove_skills_in(client.kind, dir, report);
    }
}

/// Removes every skill Flumen wrote into the skills folder `dir`.
fn remove_skills_in(kind: ClientKind, dir: &Path, report: &mut Report) {
    if let Err(err) = remove_skill_dir(&dir.join(FLUMEN_SKILL)) {
        report.problem(kind, err);
    }
    for stale in user_skill_dirs(dir) {
        if let Err(err) = remove_skill_dir(&dir.join(stale)) {
            report.problem(kind, err);
        }
    }
}

/// Removes what Connect wrote under the app's other layout, which it no
/// longer writes (Windsurf's, once Devin for Desktop is there).
fn remove_other_layout(client: &DetectedClient, report: &mut Report) {
    let Some((skills, instructions)) = &client.files.other_layout else {
        return;
    };
    if let Some(dir) = skills {
        remove_skills_in(client.kind, dir, report);
    }
    if let Some(target) = instructions
        && let Err(err) = remove_instructions(target)
    {
        report.problem(client.kind, err);
    }
}

/// The block an older Focus kept for `target`: in the same file, or for an
/// instructions file of Flumen's own, in the file of Focus's own beside it.
fn legacy_instructions(target: &Instructions) -> Instructions {
    match target {
        Instructions::Block(path) => Instructions::Block(path.clone()),
        Instructions::OwnFile(path) => Instructions::OwnFile(path.with_file_name(LEGACY_OWN_FILE)),
    }
}

/// Whether an older Focus left something of its own in an app with `files`
/// of `kind`: its MCP entry, its skill, or its block. Settings
/// then shows the app as needing an update, which takes them out.
pub fn has_legacy(kind: ClientKind, files: &AppFiles) -> bool {
    has_legacy_entry_in(kind, files)
        || files
            .skills_dir
            .as_ref()
            .is_some_and(|dir| is_legacy_skill(&dir.join(LEGACY_SKILL)))
        || files
            .instructions
            .as_ref()
            .is_some_and(|target| block::file_has_legacy_block(legacy_instructions(target).path()))
}

/// Takes out what an older Focus wrote into `client` before the rename, and
/// only what is provably its own: the `focus` MCP entry when it runs a
/// `focus.exe` or `focus-mcp.exe`, the `focus` skill folder when its mark is
/// Focus's, and the block between Focus's own markers (for Copilot, in
/// Focus's own file, which goes when nothing else is left in it).
fn remove_legacy(client: &DetectedClient, report: &mut Report) {
    let kind = client.kind;
    if let Err(err) = remove_legacy_mcp_entries(client) {
        report.problem(kind, err);
    }
    if let Some(dir) = &client.files.skills_dir {
        let old = dir.join(LEGACY_SKILL);
        if is_legacy_skill(&old)
            && let Err(err) = remove_skill_dir(&old)
        {
            report.problem(kind, err);
        }
    }
    if let Some(target) = &client.files.instructions {
        let old = legacy_instructions(target);
        if block::file_has_legacy_block(old.path()) {
            let removed = block::remove_legacy_file(old.path()).map_err(|_| {
                format!(
                    "{}: the block an older Focus wrote is damaged, so Flumen left it alone. Remove the lines from {} to {} by hand.",
                    old.path().display(),
                    block::LEGACY_START,
                    block::LEGACY_END
                )
            });
            match removed {
                Err(err) => report.problem(kind, err),
                Ok(_) => {
                    if let Instructions::OwnFile(path) = &old {
                        let rest = std::fs::read_to_string(path).unwrap_or_default();
                        if rest.replace("\r\n", "\n").trim() == OWN_FRONT_MATTER.trim() {
                            let _ = std::fs::remove_file(path);
                        }
                    }
                }
            }
        }
    }
}

/// Sets `client` up for its way in, `way`: that way's files written and
/// current, the other way's removed. `all` holds every detected app, so a
/// file another connected app still uses stays.
pub fn publish_app(
    client: &DetectedClient,
    way: WayIn,
    all: &[DetectedClient],
    p: &Publish,
) -> Report {
    let mut report = Report::default();
    let kind = client.kind;
    remove_legacy(client, &mut report);
    remove_other_layout(client, &mut report);
    match way {
        WayIn::Command => {
            let Some(command) = p.command else {
                report.problem(
                    kind,
                    "the flumen command isn't installed beside Flumen, so this app can't use it. Reinstall Flumen, or switch it to MCP.",
                );
                return report;
            };
            if let Err(err) = remove_mcp_entries(client) {
                report.problem(kind, err);
            }
            // A connection code an older Flumen wrote goes.
            if let Some(path) = &client.files.code_env
                && let Err(err) = super::clients::remove_code_env(path)
            {
                report.problem(kind, err);
            }
            publish_skills(client, SkillVia::Command, p, &mut report);
            if let Some(target) = &client.files.instructions {
                let body = block_body(
                    command,
                    p.snapshot,
                    p.settings,
                    client.files.skills_dir.is_some() && p.settings.notes_access.can_read(),
                );
                if let Err(err) = write_instructions(target, &body) {
                    report.problem(kind, err);
                }
            }
        }
        WayIn::Mcp => {
            if let Err(err) = write_mcp_entries(client, p.mcp) {
                report.problem(kind, err);
            }
            if let Some(path) = &client.files.code_env
                && let Err(err) = super::clients::remove_code_env(path)
            {
                report.problem(kind, err);
            }
            publish_skills(client, SkillVia::Mcp, p, &mut report);
            if let Some(target) = &client.files.instructions {
                let shared = used_by_other(all, p.settings, kind, |other, way| {
                    way == WayIn::Command && other.files.instructions.as_ref() == Some(target)
                });
                if !shared && let Err(err) = remove_instructions(target) {
                    report.problem(kind, err);
                }
            }
        }
    }
    report
}

/// Whether Flumen may write into the apps under `home`: Connect set them
/// up under that same folder (Windows names ignore case).
pub fn home_matches(settings: &McpSettings, home: Option<&Path>) -> bool {
    let norm = |text: &str| {
        text.trim()
            .trim_end_matches(['\\', '/'])
            .replace('/', "\\")
            .to_lowercase()
    };
    match (&settings.connected_home, home) {
        (Some(set_up), Some(home)) => norm(set_up) == norm(&home.to_string_lossy()),
        _ => false,
    }
}

/// Whether this Flumen may write into the apps: Connect set them up from
/// this same program, or from none it recorded (an older build). A dev build
/// on the installed build's data folder leaves the installed build's
/// paths in the apps until the user connects or updates them there.
pub fn exe_matches(settings: &McpSettings, exe: &Path) -> bool {
    let norm = |text: &str| text.trim().replace('/', "\\").to_lowercase();
    settings
        .connected_exe
        .as_deref()
        .is_none_or(|set_up| norm(set_up) == norm(&exe.to_string_lossy()))
}

/// Publishes every app `settings.connected` names, as it says.
pub fn publish_all(all: &[DetectedClient], p: &Publish) -> Report {
    let mut report = Report::default();
    if let Some(dir) = p.mcp_skills {
        publish_mcp_skills(dir, p, &mut report);
    }
    for client in all {
        if let Some(way) = p.settings.connected.get(client.kind.key()) {
            report.absorb(publish_app(client, *way, all, p));
        }
    }
    report
}

/// Removes everything Flumen wrote for `client`: its MCP entry, its skills,
/// and its block, except a skills folder or an instructions file another
/// app in `settings.connected` still uses. `settings` no longer has
/// `client` connected.
pub fn disconnect_app(
    client: &DetectedClient,
    all: &[DetectedClient],
    settings: &McpSettings,
) -> Report {
    let mut report = Report::default();
    let kind = client.kind;
    remove_legacy(client, &mut report);
    remove_other_layout(client, &mut report);
    if let Err(err) = remove_mcp_entries(client) {
        report.problem(kind, err);
    }
    if let Some(path) = &client.files.code_env
        && let Err(err) = super::clients::remove_code_env(path)
    {
        report.problem(kind, err);
    }
    let skills_shared = used_by_other(all, settings, kind, |other, _| {
        other.files.skills_dir.is_some() && other.files.skills_dir == client.files.skills_dir
    });
    if !skills_shared {
        remove_skills(client, &mut report);
    }
    if let Some(target) = &client.files.instructions {
        let shared = used_by_other(all, settings, kind, |other, way| {
            way == WayIn::Command && other.files.instructions.as_ref() == Some(target)
        });
        if !shared && let Err(err) = remove_instructions(target) {
            report.problem(kind, err);
        }
    }
    report
}

/// The files Connect writes for `client` with `way`, for tests and the
/// real check.
#[cfg(test)]
mod mcp_skill_tests {
    use super::*;

    #[test]
    fn the_claude_app_gets_the_user_skills_through_the_data_folder() {
        let dir = std::env::temp_dir().join(format!(
            "flumen-mcp-skills-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut settings = McpSettings {
            enabled: true,
            ..McpSettings::default()
        };
        settings
            .connected
            .insert("claude-desktop".into(), WayIn::Mcp);
        let snapshot = Snapshot {
            skills: vec![UserSkill {
                folder: "Weekly review".into(),
                index: "Look back at the week.".into(),
                notes: vec![("Steps".into(), "- One".into())],
            }],
            ..Snapshot::default()
        };
        let mcp = McpCommand {
            exe: "flumen.exe".into(),
            args: vec!["--mcp".into()],
        };
        let publish = |settings: &McpSettings| {
            publish_all(
                &[],
                &Publish {
                    settings,
                    snapshot: &snapshot,
                    command: None,
                    mcp: &mcp,
                    mcp_skills: Some(&dir),
                },
            )
        };
        assert!(publish(&settings).problems.is_empty());
        let skills = read_user_skills(&dir);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].0, "weekly-review");
        assert!(
            skills[0]
                .1
                .iter()
                .any(|(rel, text)| rel == "SKILL.md" && text.contains("Look back"))
        );
        // Disconnected: they go.
        settings.connected.remove("claude-desktop");
        publish(&settings);
        assert!(read_user_skills(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
pub fn written_paths(client: &DetectedClient, way: WayIn) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = &client.files.skills_dir {
        out.push(dir.join(FLUMEN_SKILL));
    }
    match way {
        WayIn::Command => out.extend(
            client
                .files
                .instructions
                .as_ref()
                .map(|i| i.path().to_owned()),
        ),
        WayIn::Mcp => out.extend(client.files.mcp_configs.iter().cloned()),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::clients::{ClientStatus, EnvDirs, detect_clients_in};
    use super::super::settings::{ConnectionSettings, NotesAccess};
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("flumen-publish-{name}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    fn files(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    }

    #[test]
    fn a_skill_folder_is_written_rewritten_trimmed_and_removed_by_its_mark() {
        let root = scratch("skill-dir");
        let dir = root.join("flumen");
        let first = files(&[
            ("SKILL.md", "one"),
            ("rulebooks/setup.md", "setup"),
            ("rulebooks/tidy.md", "t"),
        ]);
        assert_eq!(
            write_skill_dir(&dir, &first, "flumen").unwrap(),
            SkillWrite::Written
        );
        assert_eq!(
            write_skill_dir(&dir, &first, "flumen").unwrap(),
            SkillWrite::Unchanged
        );
        assert_eq!(read(&dir.join("rulebooks").join("setup.md")), "setup");
        // The user adds a file of their own.
        touch(&dir.join("notes.txt"), "mine");
        // A file the new set drops goes; the user's file stays.
        let second = files(&[("SKILL.md", "two"), ("rulebooks/setup.md", "setup")]);
        assert_eq!(
            write_skill_dir(&dir, &second, "flumen").unwrap(),
            SkillWrite::Written
        );
        assert!(!dir.join("rulebooks").join("tidy.md").exists());
        assert_eq!(read(&dir.join("SKILL.md")), "two");
        assert_eq!(read(&dir.join("notes.txt")), "mine");
        // Removing takes only Flumen's files; the user's keeps the folder.
        assert!(remove_skill_dir(&dir).unwrap());
        assert!(!dir.join("SKILL.md").exists() && !dir.join("rulebooks").exists());
        assert!(!dir.join(MARKER).exists());
        assert_eq!(read(&dir.join("notes.txt")), "mine");
        std::fs::remove_file(dir.join("notes.txt")).unwrap();
        write_skill_dir(&dir, &second, "flumen").unwrap();
        assert!(remove_skill_dir(&dir).unwrap());
        assert!(!dir.exists(), "an emptied folder goes");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_without_the_mark_is_never_touched() {
        let root = scratch("not-ours");
        let dir = root.join("flumen");
        touch(&dir.join("SKILL.md"), "the user's own");
        let ours = files(&[("SKILL.md", "Flumen's")]);
        assert_eq!(
            write_skill_dir(&dir, &ours, "flumen").unwrap(),
            SkillWrite::NotOurs
        );
        assert!(!remove_skill_dir(&dir).unwrap());
        assert_eq!(read(&dir.join("SKILL.md")), "the user's own");
        assert!(!dir.join(MARKER).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_tampered_mark_never_reaches_outside_its_folder() {
        let root = scratch("tampered");
        let dir = root.join("skills").join("flumen");
        let outside = root.join("precious.txt");
        touch(&outside, "keep");
        touch(&dir.join("SKILL.md"), "x");
        touch(
            &dir.join(MARKER),
            r#"{"source":"flumen","files":["SKILL.md","../../precious.txt","C:\\Windows\\x","/etc/x",".flumen",".focus"]}"#,
        );
        assert!(remove_skill_dir(&dir).unwrap());
        assert_eq!(read(&outside), "keep");
        assert!(!dir.exists());
        // A mark Flumen can't read still marks the folder, with nothing to remove.
        touch(&dir.join("mine.md"), "mine");
        touch(&dir.join(MARKER), "not json");
        assert!(remove_skill_dir(&dir).unwrap());
        assert_eq!(read(&dir.join("mine.md")), "mine");
        assert!(write_skill_dir(&dir, &files(&[("../x.md", "x")]), "flumen").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn user_skills_get_names_descriptions_and_windows_safe_files() {
        assert_eq!(
            skill_slug("Weekly review").as_deref(),
            Some("weekly-review")
        );
        assert_eq!(
            skill_slug("  Release -- v2!! ").as_deref(),
            Some("release-v2")
        );
        assert_eq!(skill_slug("???"), None);
        assert_eq!(skill_slug(&"a".repeat(80)).unwrap().len(), 64);
        let skill = UserSkill {
            folder: "Release".into(),
            index:
                "# Release\n\n- Use when the user says \"ship it\": bump, build, tag.\n\n1. Bump."
                    .into(),
            notes: vec![
                ("Installer".into(), "Run the installer.".into()),
                ("CON".into(), "device".into()),
                ("a/b: c?".into(), "odd".into()),
                ("installer".into(), "same name, other case".into()),
            ],
        };
        let out = user_skill_files(&skill, "release");
        assert_eq!(out[0].0, "SKILL.md");
        assert!(out[0].1.starts_with(
            "---\nname: release\ndescription: \"Use when the user says \\\"ship it\\\": bump, build, tag.\"\n---\n\n# Release"
        ));
        let names: Vec<&str> = out.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "SKILL.md",
                "Installer.md",
                "CON_.md",
                "a-b- c-.md",
                "installer 2.md"
            ]
        );
        assert!(out.iter().all(|(rel, _)| safe_rel(rel)));
        let bare = UserSkill {
            folder: "Notes".into(),
            index: "# Only a heading".into(),
            notes: vec![],
        };
        assert!(
            user_skill_files(&bare, "notes")[0]
                .1
                .contains("The user's Notes skill")
        );
    }

    #[test]
    fn a_skills_name_is_plain_ascii_and_its_own() {
        for (folder, name) in [
            ("code-review", "code-review"),
            ("Code Review", "code-review"),
            ("Résumé", "resume"),
            // The same letters, each accent a character of its own.
            ("Re\u{301}sume\u{301}", "resume"),
            ("İş Planı", "is-plani"),
            ("Übergröße", "ubergrosse"),
            ("Łódź", "lodz"),
            ("🚀 Ship", "ship"),
        ] {
            assert_eq!(skill_slug(folder).as_deref(), Some(name), "{folder}");
        }
        // No letter of these has an ASCII form: each gets a name that stays
        // the same, whatever its case, and isn't another's.
        let names: Vec<String> = ["週報", "週報 v2", "日報 v2", "Обзор кода", "주간 보고"]
            .iter()
            .map(|folder| skill_slug(folder).unwrap())
            .collect();
        assert!(names[0].starts_with("skill-"), "{names:?}");
        assert!(names[1].starts_with("v2-"), "{names:?}");
        assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), names.len());
        assert_eq!(skill_slug("обзор КОДА").as_ref(), Some(&names[3]));
        let long = skill_slug(&format!("{}週", "a-".repeat(60))).unwrap();
        for name in names.iter().chain([&long]) {
            assert!(
                name.len() <= NAME_MAX
                    && name.split('-').all(|part| !part.is_empty()
                        && part.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9'))),
                "{name}"
            );
        }
    }

    #[test]
    fn a_name_yaml_could_misread_is_quoted() {
        for (slug, written) in [
            ("code-review", "name: code-review\n"),
            ("2026", "name: \"2026\"\n"),
            ("2026-12-01", "name: \"2026-12-01\"\n"),
            ("on", "name: \"on\"\n"),
        ] {
            let skill = UserSkill {
                folder: slug.into(),
                index: "Use it.".into(),
                notes: vec![],
            };
            let main = &user_skill_files(&skill, slug)[0].1;
            assert!(main.contains(written), "{main}");
        }
    }

    #[test]
    fn a_long_description_and_body_reach_the_apps_whole() {
        let main = |line: &str, body: &str| {
            let skill = UserSkill {
                folder: "code-review".into(),
                index: format!("{line}\n\n{body}"),
                notes: vec![],
            };
            user_skill_files(&skill, "code-review")[0].1.clone()
        };
        let body: String = (1..=600).map(|n| format!("{n}. Step.\n")).collect();
        for length in [199, 350, 1_024] {
            let line = "é".repeat(length);
            let text = main(&line, &body);
            assert!(
                text.contains(&format!("description: \"{line}\"\n")),
                "{length}"
            );
            assert!(text.ends_with("600. Step.\n"));
        }
        // Over the limit the apps would refuse the skill, so its
        // description is cut. The body still has the whole line.
        let line = "é".repeat(1_100);
        let text = main(&line, "");
        assert!(text.contains(&format!("description: \"{}\"\n", "é".repeat(1_024))));
        assert!(text.contains(&line));
    }

    /// Every switch on, as most connections are.
    fn all_on() -> McpSettings {
        McpSettings {
            enabled: true,
            notes_access: NotesAccess::ReadWrite,
            allow_tasks: true,
            allow_timer: true,
            allow_trash: true,
            ..McpSettings::default()
        }
    }

    /// The skill's frontmatter description, as an app's skill list shows it.
    fn skill_description() -> String {
        let skill = &rendered_skill_files(&SkillFlavor::for_settings(
            SkillVia::Command,
            &all_on(),
            "flumen",
        ))[0]
            .1;
        let front = skill
            .strip_prefix("---\nname: flumen\ndescription: ")
            .unwrap();
        front[..front.find('\n').unwrap()].to_owned()
    }

    #[test]
    fn the_block_names_preferences_in_the_ai_folder() {
        let snapshot = Snapshot {
            always: vec!["Use PowerShell.".into()],
            topics: vec!["Git".into()],
            setup_done: true,
            home: "AI".into(),
            ..Snapshot::default()
        };
        let body = block_body("flumen", &snapshot, &all_on(), true);
        assert!(
            body.contains("Preferences for every AI app (AI/Preferences/Index):"),
            "{body}"
        );
        assert!(
            body.contains("Git → `flumen read note=AI/Preferences/Git`"),
            "{body}"
        );
    }

    #[test]
    fn the_block_names_topics_but_never_a_project() {
        let snapshot = Snapshot {
            always: vec!["Use PowerShell.".into(), "Be brief.".into()],
            always_truncated: true,
            topics: vec!["3D".into(), "Git".into()],
            skills: vec![],
            setup_done: true,
            home: String::new(),
        };
        let body = block_body("flumen", &snapshot, &all_on(), true);
        assert!(body.contains("- Use PowerShell.\n- Be brief.\n- (More lines"));
        assert!(
            body.contains("Before work of these kinds, read its note: 3D → `flumen read note=Preferences/3D`, Git → `flumen read note=Preferences/Git`."),
            "{body}"
        );
        assert!(body.contains("the `flumen` skill has the rest"));
        // The old layout: notes go where its Index says, and the jobs'
        // paths are from the top level.
        assert!(
            body.contains(
                "goes into Flumen, where its `Index` says, or a folder they name, not only the chat."
            ),
            "{body}"
        );
        assert!(
            body.contains("`flumen read note=Projects/Flumen/Log,Index`"),
            "{body}"
        );
        // The AI folder, as it is spelled.
        for home in ["AI", "ai"] {
            let in_home = Snapshot {
                home: home.into(),
                ..snapshot.clone()
            };
            let body = block_body("flumen", &in_home, &all_on(), true);
            assert!(
                body.contains(&format!(
                    "goes into Flumen's `{home}` folder, or a folder they name, not only the chat."
                )) && body.contains(&format!(
                    "`flumen read note={home}/Projects/Flumen/Log,{home}/Index`"
                )),
                "{body}"
            );
        }
        let notes_off = McpSettings {
            notes_access: NotesAccess::Off,
            ..all_on()
        };
        let off = block_body("flumen", &snapshot, &notes_off, false);
        assert!(!off.contains("PowerShell") && off.contains("`flumen help` lists the tools"));
        assert!(off.contains("not only the chat."));
        assert!(
            !off.contains("context") && !off.contains("flumen note"),
            "{off}"
        );
        // An Always line can't end the block early.
        let sneaky = Snapshot {
            always: vec![block::END.into()],
            ..Snapshot::default()
        };
        let text = block::upsert("", &block_body("flumen", &sneaky, &all_on(), true)).unwrap();
        assert!(block::read(&text).is_ok());
    }

    /// A topic with its lines, as `gather_snapshot` gives it.
    fn topic(title: &str, lines: &[&str]) -> AiTopic {
        AiTopic {
            title: title.into(),
            lines: lines.iter().map(|line| (*line).to_owned()).collect(),
            truncated: false,
        }
    }

    #[test]
    fn short_topics_come_whole_and_long_ones_keep_their_read() {
        let rust = topic(
            "Rust",
            &["Use anyhow for errors.", "No unwrap in library code."],
        );
        let snapshot = Snapshot {
            topics: vec![
                topic(
                    "3D",
                    &[&"x".repeat(290), &"y".repeat(290), &"z".repeat(290)],
                ),
                "Git".into(),
                AiTopic {
                    truncated: true,
                    ..topic("Long", &["One of many."])
                },
                rust.clone(),
            ],
            setup_done: true,
            ..Snapshot::default()
        };
        let body = block_body("flumen", &snapshot, &all_on(), true);
        // The short topic comes whole, with every line.
        assert!(
            body.contains("\n\nBefore work of these kinds, follow these preferences:\n- Rust: Use anyhow for errors.; No unwrap in library code.\n\n"),
            "{body}"
        );
        // One too long for the room, one Flumen has no lines of, and one with
        // more lines than it holds keep their read.
        assert!(
            body.contains("read its note: 3D → `flumen read note=Preferences/3D`, Git → `flumen read note=Preferences/Git`, Long → `flumen read note=Preferences/Long`."),
            "{body}"
        );
        assert!(
            !body.contains("xxx") && !body.contains("One of many"),
            "{body}"
        );
        // With every topic short, there is no read to make.
        let short = Snapshot {
            topics: vec![rust.clone()],
            ..snapshot.clone()
        };
        let body = block_body("flumen", &short, &all_on(), true);
        assert!(
            body.contains("- Rust: Use anyhow") && !body.contains("read its note"),
            "{body}"
        );
        // An edit to a topic changes the snapshot, so Connect publishes
        // again, and the block it writes.
        let edited = Snapshot {
            topics: vec![topic("Rust", &["Use thiserror for errors."])],
            ..short.clone()
        };
        assert_ne!(edited, short);
        let after = block_body("flumen", &edited, &all_on(), true);
        assert!(
            after.contains("- Rust: Use thiserror for errors.") && !after.contains("library code")
        );
        // A topic's line is cut to the Always lines' limit.
        let long_line = Snapshot {
            topics: vec![topic("Rust", &[&"w".repeat(400)])],
            ..short.clone()
        };
        let body = block_body("flumen", &long_line, &all_on(), true);
        assert!(
            body.contains(&format!("- Rust: {}…", "w".repeat(LINE_MAX - 1))),
            "{body}"
        );
        // A line or a title that reads as the block's end can't end it.
        let sneaky = Snapshot {
            topics: vec![
                topic("Rust", &[block::END, &format!("x\n{}", block::END)]),
                topic(block::END, &["y"]),
            ],
            ..Snapshot::default()
        };
        let body = block_body("flumen", &sneaky, &all_on(), true);
        let text = block::upsert("", &body).unwrap();
        let read_back = block::read(&text).unwrap().unwrap();
        assert!(
            read_back.contains("- Rust: <!-- flumen:end -->; x <!-- flumen:end -->"),
            "{read_back}"
        );
        assert!(
            read_back.trim_end().ends_with(body.lines().last().unwrap()),
            "{read_back}"
        );
    }

    #[test]
    fn the_block_gives_the_one_call_jobs_and_fits_two_thousand_with_the_description() {
        // The longest the block is without the user's own lines: every
        // switch on, setup still to run, one short Always line and topic.
        let snapshot = Snapshot {
            always: vec!["A.".into()],
            topics: vec!["Git".into()],
            ..Snapshot::default()
        };
        let body = block_body("flumen", &snapshot, &all_on(), true);
        let description = skill_description();
        let size = body.chars().count() + description.chars().count();
        eprintln!(
            "block {} + description {} = {size}:\n{body}",
            body.chars().count(),
            description.chars().count()
        );
        assert!(size <= 2_000, "the block and the description take {size}");
        // A folder with one short Rust topic: the topic's text is the
        // user's own, so only the words around it count.
        let rust_line = "Use anyhow for errors, never unwrap in library code.";
        let with_rust = Snapshot {
            topics: vec![topic("Rust", &[rust_line])],
            ..snapshot.clone()
        };
        let rust_body = block_body("flumen", &with_rust, &all_on(), true);
        let whole = rust_body.chars().count();
        let own = whole - rust_line.chars().count() - "A.".chars().count();
        eprintln!(
            "block with one short Rust topic: {whole} with the user's lines, {own} without; with the description {}",
            own + description.chars().count()
        );
        assert!(own + description.chars().count() <= 2_000, "{own}");
        for job in [
            "`flumen note text=",
            "`flumen log text=",
            "`flumen decide title=",
            "`flumen tick step=",
            "`flumen search query=",
            "`flumen read note=",
            "`flumen create_task title=",
            "`flumen timer action=start minutes=25 task=",
            "`flumen create_page kind=preference topic=Rust rule=",
        ] {
            assert!(body.contains(job), "{job}: {body}");
        }
        // Found in testing: one command per shell call, the Log job says
        // when, and each topic comes with its read.
        assert!(
            body.contains("the `flumen` command, one per shell call"),
            "{body}"
        );
        assert!(body.contains("- A Log line after you change project files:"));
        assert!(body.contains(
            "Before work of these kinds, read its note: Git → `flumen read note=Preferences/Git`."
        ));
        let many = Snapshot {
            topics: vec!["3D printing".into(), "Rust".into()],
            ..snapshot.clone()
        };
        let body_many = block_body("flumen", &many, &all_on(), true);
        assert!(
            body_many.contains("3D printing → `flumen read note=\"Preferences/3D printing\"`, Rust → `flumen read note=Preferences/Rust`."),
            "{body_many}"
        );
        assert!(body.contains("give `model=\"<your model>\"` on the first."));
        assert!(body.contains("Run `flumen context` only if work needs the project or layout"));
        assert!(body.contains("Flumen isn't set up yet: offer once in the chat language"));
        for gone in [
            "At the start of each task",
            "first Flumen call",
            "root_index",
            "flumen view",
        ] {
            assert!(!body.contains(gone), "{gone}: {body}");
        }
        // Set up, or read-only: no offer.
        let done = Snapshot {
            setup_done: true,
            ..snapshot.clone()
        };
        assert!(!block_body("flumen", &done, &all_on(), true).contains("set up"));
        let read_only = McpSettings {
            notes_access: NotesAccess::ReadOnly,
            ..all_on()
        };
        let read = block_body("flumen", &snapshot, &read_only, true);
        assert!(
            !read.contains("set up") && !read.contains("flumen note"),
            "{read}"
        );
        assert!(read.contains("`flumen search query=") && read.contains("`flumen create_task"));
        // A job whose tool is off isn't offered; the timer runs alone with
        // tasks off.
        let no_tasks = McpSettings {
            allow_tasks: false,
            ..all_on()
        };
        let body = block_body("flumen", &done, &no_tasks, false);
        assert!(
            !body.contains("create_task") && !body.contains("task="),
            "{body}"
        );
        assert!(body.contains("`flumen timer action=start minutes=25`"));
        assert!(body.contains("`flumen help` lists the tools"));
        // A command given as a full path is the one every example runs.
        let path = block_body(
            r"C:\Program Files\Flumen\bin\flumen.exe",
            &done,
            &all_on(),
            true,
        );
        assert!(
            path.contains("`\"C:/Program Files/Flumen/bin/flumen.exe\" note text=")
                && path.contains("Run `\"C:/Program Files/Flumen/bin/flumen.exe\" context`"),
            "{path}"
        );
    }

    struct Rig {
        root: PathBuf,
        home: PathBuf,
        dirs: EnvDirs,
        mcp: McpCommand,
    }

    impl Rig {
        fn new(name: &str) -> Rig {
            let root = scratch(name);
            let home = root.join("home");
            let dirs = EnvDirs::for_test(&root).with(&[
                ClientKind::ClaudeCode,
                ClientKind::ClaudeDesktop,
                ClientKind::Codex,
                ClientKind::Antigravity,
                ClientKind::GeminiCli,
            ]);
            let mcp = McpCommand {
                exe: root.join("flumen.exe"),
                args: vec!["--mcp".into()],
            };
            Rig {
                root,
                home,
                dirs,
                mcp,
            }
        }

        fn detect(&self, settings: &McpSettings) -> Vec<DetectedClient> {
            detect_clients_in(&self.dirs, &self.mcp, settings)
        }

        fn client(&self, settings: &McpSettings, kind: ClientKind) -> DetectedClient {
            self.detect(settings)
                .into_iter()
                .find(|c| c.kind == kind)
                .unwrap()
        }

        fn publish(&self, settings: &McpSettings, snapshot: &Snapshot) -> Report {
            let all = self.detect(settings);
            publish_all(
                &all,
                &Publish {
                    settings,
                    snapshot,
                    command: Some("flumen"),
                    mcp: &self.mcp,
                    mcp_skills: None,
                },
            )
        }

        fn disconnect(&self, settings: &mut McpSettings, kind: ClientKind) -> Report {
            let all = self.detect(settings);
            settings.connected.remove(kind.key());
            let client = all.iter().find(|c| c.kind == kind).unwrap();
            disconnect_app(client, &all, settings)
        }
    }

    fn settings_with(connected: &[(ClientKind, WayIn)]) -> McpSettings {
        let mut settings = McpSettings {
            enabled: true,
            notes_access: NotesAccess::ReadWrite,
            ..McpSettings::default()
        };
        for (kind, way) in connected {
            settings.connected.insert(kind.key().into(), *way);
        }
        settings
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            always: vec!["Use PowerShell, not bash. (2026-11-26, Claude Code)".into()],
            always_truncated: false,
            topics: vec!["Git".into()],
            skills: vec![UserSkill {
                folder: "Weekly review".into(),
                index: "Use on Fridays to review the week.\n\n1. Read the log.".into(),
                notes: vec![("Checklist".into(), "- Inbox zero".into())],
            }],
            setup_done: true,
            home: String::new(),
        }
    }

    #[test]
    fn an_update_takes_out_what_focus_wrote_and_only_that() {
        let rig = Rig::new("legacy");
        let settings = settings_with(&[(ClientKind::ClaudeCode, WayIn::Command)]);
        // What an installed Focus left in Claude Code: its MCP entry, its
        // skill, and its block, beside the user's own `focus` server.
        let claude_json = rig.home.join(".claude.json");
        touch(
            &claude_json,
            r#"{"mcpServers":{"focus":{"command":"C:\\Users\\me\\AppData\\Local\\Programs\\Focus\\focus.exe","args":["--mcp","--app","claude-code"]},"other":{"command":"x"}}}"#,
        );
        let skills = rig.home.join(".claude").join("skills");
        let old_skill = skills.join("focus");
        touch(&old_skill.join("SKILL.md"), "---\nname: focus\n---\n");
        touch(
            &old_skill.join(LEGACY_MARKER),
            r#"{"source":"focus","files":["SKILL.md"]}"#,
        );
        // A user skill an older Focus copied from Skills/Release.
        let release = skills.join("release");
        touch(&release.join("SKILL.md"), "old release");
        touch(
            &release.join(LEGACY_MARKER),
            r#"{"source":"Skills/Release","files":["SKILL.md"]}"#,
        );
        let claude_md = rig.home.join(".claude").join("CLAUDE.md");
        let mine = "# My rules\n";
        touch(
            &claude_md,
            &format!("{mine}\n<!-- focus:start -->\n## Focus\n<!-- focus:end -->\n"),
        );

        let client = rig.client(&settings, ClientKind::ClaudeCode);
        assert_eq!(
            client.status,
            ClientStatus::NeedsUpdate,
            "only the old files: an update"
        );
        // Not connected in Settings at all, the old files still ask for one.
        let none = rig.client(
            &McpSettings {
                enabled: true,
                ..McpSettings::default()
            },
            ClientKind::ClaudeCode,
        );
        assert_eq!(none.status, ClientStatus::NeedsUpdate);

        let mut snap = snapshot();
        snap.skills[0].folder = "Release".into();
        rig.publish(&settings, &snap);
        let config: Value = serde_json::from_str(&read(&claude_json)).unwrap();
        assert!(
            config["mcpServers"].get("focus").is_none(),
            "Focus's entry is gone"
        );
        assert_eq!(config["mcpServers"]["other"]["command"], "x");
        assert!(!old_skill.exists(), "Focus's skill is gone");
        assert!(read(&skills.join("flumen").join("SKILL.md")).contains("name: flumen"));
        assert_ne!(
            read(&release.join("SKILL.md")),
            "old release",
            "the user skill is Flumen's to rewrite"
        );
        assert!(release.join(MARKER).is_file() && !release.join(LEGACY_MARKER).exists());
        let md = read(&claude_md);
        assert!(
            md.starts_with(mine)
                && !md.contains("focus:start")
                && md.contains("<!-- flumen:start -->")
        );
        assert_eq!(
            rig.client(&settings, ClientKind::ClaudeCode).status,
            ClientStatus::Connected
        );

        // What isn't Focus's own stays: a `focus` server running something
        // else, and a `focus` skill folder without Focus's mark.
        let theirs = r#"{"mcpServers":{"focus":{"command":"C:\\Tools\\focus-timer.exe"}}}"#;
        touch(&claude_json, theirs);
        touch(&old_skill.join("SKILL.md"), "the user's own");
        rig.publish(&settings, &snap);
        let config: Value = serde_json::from_str(&read(&claude_json)).unwrap();
        assert_eq!(
            config["mcpServers"]["focus"]["command"],
            r"C:\Tools\focus-timer.exe"
        );
        assert_eq!(read(&old_skill.join("SKILL.md")), "the user's own");

        // A disconnect takes Focus's leftovers too.
        touch(
            &claude_json,
            r#"{"mcpServers":{"focus":{"command":"C:\\Focus\\focus-mcp.exe"}}}"#,
        );
        let mut settings = settings;
        rig.disconnect(&mut settings, ClientKind::ClaudeCode);
        let config: Value = serde_json::from_str(&read(&claude_json)).unwrap();
        assert!(config["mcpServers"].get("focus").is_none());
        let _ = std::fs::remove_dir_all(&rig.root);
    }

    #[test]
    fn copilot_loses_the_file_focus_wrote_for_it() {
        let rig = Rig::new("legacy-copilot");
        std::fs::create_dir_all(
            rig.home
                .join(".vscode")
                .join("extensions")
                .join("github.copilot-chat-1.0"),
        )
        .unwrap();
        let instructions = rig.home.join(".copilot").join("instructions");
        let old = instructions.join("focus.instructions.md");
        touch(
            &old,
            "---\napplyTo: \"**\"\n---\n<!-- focus:start -->\nold\n<!-- focus:end -->\n",
        );
        let settings = settings_with(&[(ClientKind::Copilot, WayIn::Command)]);
        assert_eq!(
            rig.client(&settings, ClientKind::Copilot).status,
            ClientStatus::NeedsUpdate
        );
        rig.publish(&settings, &snapshot());
        assert!(!old.exists(), "a file that held only Focus's block goes");
        assert!(instructions.join("flumen.instructions.md").is_file());
        let _ = std::fs::remove_dir_all(&rig.root);
    }

    #[test]
    fn connect_switch_and_disconnect_write_and_remove_exactly_flumen_s_files() {
        let rig = Rig::new("apps");
        let claude_md = rig.home.join(".claude").join("CLAUDE.md");
        let mine = "# My rules\r\n\r\nNever push to main.\r\n";
        touch(&claude_md, mine);
        let claude_json = rig.home.join(".claude.json");
        touch(
            &claude_json,
            r#"{"theme":"dark","mcpServers":{"other":{"command":"x"}}}"#,
        );
        let own_skill = rig
            .home
            .join(".claude")
            .join("skills")
            .join("weekly-review");
        touch(&own_skill.join("SKILL.md"), "the user's own weekly review");

        // Connect Claude Code by command and Codex by MCP.
        let mut settings = settings_with(&[
            (ClientKind::ClaudeCode, WayIn::Command),
            (ClientKind::Codex, WayIn::Mcp),
        ]);
        settings.connections.insert(
            "codex".into(),
            ConnectionSettings {
                way: Some(WayIn::Mcp),
            },
        );
        let report = rig.publish(&settings, &snapshot());
        assert!(report.problems.is_empty(), "{report:?}");
        assert_eq!(
            report.notes.len(),
            1,
            "the user's own weekly-review is left alone: {report:?}"
        );
        assert!(report.notes[0].contains("weekly-review"));

        let skills = rig.home.join(".claude").join("skills");
        let skill_md = read(&skills.join("flumen").join("SKILL.md"));
        assert!(skill_md.contains("name: flumen") && skill_md.contains("flumen context"));
        assert!(
            skills
                .join("flumen")
                .join("rulebooks")
                .join("setup.md")
                .is_file()
        );
        assert!(skills.join("flumen").join(MARKER).is_file());
        assert_eq!(
            read(&own_skill.join("SKILL.md")),
            "the user's own weekly review"
        );
        let claude_text = read(&claude_md);
        assert!(
            claude_text.starts_with(mine),
            "the user's text stays first and whole"
        );
        assert!(
            claude_text.contains("- Use PowerShell, not bash.")
                && claude_text.contains("Git → `flumen read note=Preferences/Git`.")
        );
        let claude_cfg: Value = serde_json::from_str(&read(&claude_json)).unwrap();
        assert!(
            claude_cfg["mcpServers"].get("flumen").is_none(),
            "the command way writes no MCP entry"
        );

        let codex_skills = rig.home.join(".agents").join("skills");
        assert!(read(&codex_skills.join("flumen").join("SKILL.md")).contains("search {"));
        let review = read(&codex_skills.join("weekly-review").join("SKILL.md"));
        assert!(
            review.contains("name: weekly-review")
                && review.contains("description: \"Use on Fridays")
        );
        assert_eq!(
            read(&codex_skills.join("weekly-review").join("Checklist.md")),
            "- Inbox zero\n"
        );
        let codex_toml = read(&rig.home.join(".codex").join("config.toml"));
        assert!(
            codex_toml.contains("[mcp_servers.flumen]")
                && codex_toml.contains("\"--app\", \"codex\"")
        );
        assert!(
            !rig.home.join(".codex").join("AGENTS.md").exists(),
            "MCP writes no block"
        );
        let found = rig.detect(&settings);
        for kind in [ClientKind::ClaudeCode, ClientKind::Codex] {
            let client = found.iter().find(|c| c.kind == kind).unwrap();
            assert_eq!(client.status, ClientStatus::Connected, "{kind:?}");
        }

        // A preference changes: only the inside of the block changes.
        let mut changed = snapshot();
        changed.always.push("Answer in English.".into());
        changed.skills.clear();
        rig.publish(&settings, &changed);
        let text = read(&claude_md);
        assert!(text.starts_with(mine) && text.contains("- Answer in English."));
        assert!(
            !codex_skills.join("weekly-review").exists(),
            "a skill gone from Skills/ goes"
        );

        // Switch Codex to the command: its MCP entry goes, its block comes.
        settings.connected.insert("codex".into(), WayIn::Command);
        settings.connections.remove("codex");
        rig.publish(&settings, &changed);
        assert!(!read(&rig.home.join(".codex").join("config.toml")).contains("mcp_servers.flumen"));
        assert!(read(&rig.home.join(".codex").join("AGENTS.md")).contains(block::START));
        assert!(read(&codex_skills.join("flumen").join("SKILL.md")).contains("flumen search"));

        // Disconnect both: everything Flumen wrote goes, the user's stays.
        assert!(
            rig.disconnect(&mut settings, ClientKind::ClaudeCode)
                .problems
                .is_empty()
        );
        assert!(
            rig.disconnect(&mut settings, ClientKind::Codex)
                .problems
                .is_empty()
        );
        assert_eq!(read(&claude_md), mine);
        assert!(!skills.join("flumen").exists());
        assert_eq!(
            read(&own_skill.join("SKILL.md")),
            "the user's own weekly review"
        );
        assert!(!rig.home.join(".codex").join("AGENTS.md").exists());
        assert!(!codex_skills.join("flumen").exists());
        let claude_cfg: Value = serde_json::from_str(&read(&claude_json)).unwrap();
        assert_eq!(claude_cfg["theme"], "dark");
        assert_eq!(claude_cfg["mcpServers"]["other"]["command"], "x");
        assert!(
            rig.detect(&settings)
                .iter()
                .all(|c| c.status == ClientStatus::NotConnected)
        );
        let _ = std::fs::remove_dir_all(&rig.root);
    }

    #[test]
    fn a_shared_gemini_md_keeps_its_block_until_the_last_app_goes() {
        let rig = Rig::new("shared");
        let gemini_md = rig.home.join(".gemini").join("GEMINI.md");
        let mut settings = settings_with(&[
            (ClientKind::Antigravity, WayIn::Command),
            (ClientKind::GeminiCli, WayIn::Command),
        ]);
        assert!(rig.publish(&settings, &snapshot()).problems.is_empty());
        assert_eq!(read(&gemini_md).matches(block::START).count(), 1);
        rig.disconnect(&mut settings, ClientKind::GeminiCli);
        assert!(
            read(&gemini_md).contains(block::START),
            "Antigravity still reads it"
        );
        assert!(
            !rig.home
                .join(".gemini")
                .join("skills")
                .join("flumen")
                .exists()
        );
        assert!(
            rig.home
                .join(".gemini")
                .join("config")
                .join("skills")
                .join("flumen")
                .exists()
        );
        rig.disconnect(&mut settings, ClientKind::Antigravity);
        assert!(
            !gemini_md.exists(),
            "Flumen made it, and it held only the block"
        );
        let _ = std::fs::remove_dir_all(&rig.root);
    }

    #[test]
    fn a_damaged_block_is_refused_and_said_and_notes_off_writes_no_skill() {
        let rig = Rig::new("damaged");
        let claude_md = rig.home.join(".claude").join("CLAUDE.md");
        let damaged = "# Mine\n<!-- flumen:start -->\nhalf a block\n";
        touch(&claude_md, damaged);
        let mut settings = settings_with(&[(ClientKind::ClaudeCode, WayIn::Command)]);
        let report = rig.publish(&settings, &snapshot());
        assert_eq!(report.problems.len(), 1);
        assert!(report.problems[0].contains("damaged"), "{report:?}");
        assert_eq!(read(&claude_md), damaged);
        assert_eq!(
            rig.client(&settings, ClientKind::ClaudeCode).status,
            ClientStatus::Connected
        );

        touch(&claude_md, "# Mine\n");
        settings.notes_access = NotesAccess::Off;
        assert!(rig.publish(&settings, &snapshot()).problems.is_empty());
        let skills = rig.home.join(".claude").join("skills");
        assert!(!skills.join("flumen").exists(), "notes off: no skill");
        let text = read(&claude_md);
        assert!(text.contains("`flumen help` lists") && !text.contains("PowerShell"));

        // Read only: the skills and the Always lines come back.
        settings.notes_access = NotesAccess::ReadOnly;
        rig.publish(&settings, &snapshot());
        assert!(skills.join("flumen").exists());
        assert!(skills.join("weekly-review").exists());
        let text = read(&claude_md);
        assert!(text.contains("PowerShell"));
        let _ = std::fs::remove_dir_all(&rig.root);
    }

    #[test]
    fn copilot_gets_a_file_of_flumen_s_own_and_no_command_means_no_command_way() {
        let rig = Rig::new("copilot");
        std::fs::create_dir_all(
            rig.home
                .join(".vscode")
                .join("extensions")
                .join("github.copilot-chat-1"),
        )
        .unwrap();
        let mut settings = settings_with(&[(ClientKind::Copilot, WayIn::Command)]);
        assert!(rig.publish(&settings, &snapshot()).problems.is_empty());
        let own = rig
            .home
            .join(".copilot")
            .join("instructions")
            .join("flumen.instructions.md");
        let text = read(&own);
        assert!(text.starts_with("---\napplyTo: \"**\"\n---\n") && text.contains(block::START));
        // Lines the user adds to it stay through a rewrite and a disconnect.
        std::fs::write(&own, format!("{text}\nMy own line.\n")).unwrap();
        let mut changed = snapshot();
        changed.always.push("Answer in English.".into());
        rig.publish(&settings, &changed);
        let text = read(&own);
        assert!(text.contains("Answer in English.") && text.ends_with("My own line.\n"));
        rig.disconnect(&mut settings, ClientKind::Copilot);
        assert!(read(&own).contains("My own line.") && !read(&own).contains(block::START));
        std::fs::remove_file(&own).unwrap();
        settings.connected.insert("copilot".into(), WayIn::Command);
        rig.publish(&settings, &snapshot());
        rig.disconnect(&mut settings, ClientKind::Copilot);
        assert!(!own.exists(), "a file holding only what Flumen wrote goes");
        // A file of that name Flumen didn't write stays.
        touch(&own, "the user's");
        settings.connected.insert("copilot".into(), WayIn::Command);
        let report = rig.publish(&settings, &snapshot());
        assert!(report.problems[0].contains("didn't write it"));
        rig.disconnect(&mut settings, ClientKind::Copilot);
        assert_eq!(read(&own), "the user's");

        let all = rig.detect(&settings);
        let claude = all
            .iter()
            .find(|c| c.kind == ClientKind::ClaudeCode)
            .unwrap();
        let p = Publish {
            settings: &settings,
            snapshot: &Snapshot::default(),
            command: None,
            mcp: &rig.mcp,
            mcp_skills: None,
        };
        let report = publish_app(claude, WayIn::Command, &all, &p);
        assert!(report.problems[0].contains("isn't installed"));
        assert!(!rig.home.join(".claude").join("skills").exists());
        let _ = std::fs::remove_dir_all(&rig.root);
    }

    #[test]
    fn long_always_lines_and_topics_are_cut_in_the_block() {
        let snapshot = Snapshot {
            always: vec!["x".repeat(5_000)],
            always_truncated: false,
            topics: vec!["t".repeat(400).into(); 5],
            skills: vec![],
            setup_done: true,
            home: String::new(),
        };
        let body = block_body("flumen", &snapshot, &all_on(), true);
        let plain = block_body(
            "flumen",
            &Snapshot {
                setup_done: true,
                ..Snapshot::default()
            },
            &all_on(),
            true,
        );
        // Each is cut to its most: an Always line to 300, a topic's name to
        // 40, and the topics with their reads to 900.
        let added = body.chars().count() - plain.chars().count();
        assert!(added < 1_100, "{added}");
        assert!(body.contains('…'));
    }

    #[test]
    fn flumen_writes_only_into_the_home_folder_connect_set_the_apps_up_in() {
        let mut settings = McpSettings::default();
        let home = Path::new(r"C:\Users\me");
        assert!(
            !home_matches(&settings, Some(home)),
            "a hand-written list of apps writes nothing"
        );
        settings.connected_home = Some(r"c:/users/ME/".into());
        assert!(home_matches(&settings, Some(home)));
        assert!(!home_matches(&settings, Some(Path::new(r"C:\Users\other"))));
        assert!(!home_matches(&settings, None));
    }

    #[test]
    fn written_paths_name_each_way_s_files() {
        let rig = Rig::new("paths");
        let settings = settings_with(&[]);
        let claude = rig.client(&settings, ClientKind::ClaudeCode);
        let command = written_paths(&claude, WayIn::Command);
        assert!(command.contains(&rig.home.join(".claude").join("CLAUDE.md")));
        let mcp = written_paths(&claude, WayIn::Mcp);
        assert!(mcp.contains(&rig.home.join(".claude.json")));
        let _ = std::fs::remove_dir_all(&rig.root);
    }

    #[test]
    fn a_switch_to_devin_takes_out_what_connect_wrote_for_windsurf() {
        let mut rig = Rig::new("devin");
        rig.dirs = rig.dirs.with(&[ClientKind::Windsurf]);
        let way = ClientKind::Windsurf.default_way();
        let mut settings = settings_with(&[(ClientKind::Windsurf, way)]);
        let windsurf = rig.home.join(".codeium").join("windsurf");
        let old_skill = windsurf.join("skills").join(FLUMEN_SKILL);
        let old_rules = windsurf.join("memories").join("global_rules.md");
        rig.publish(&settings, &snapshot());
        assert!(old_skill.join(MARKER).is_file(), "Windsurf's layout first");
        let had_rules = old_rules.is_file() && read(&old_rules).contains("flumen:start");
        let has_block = |path: &Path| path.is_file() && read(path).contains("flumen:start");
        // Devin for Desktop comes: the next publish writes its layout and
        // takes Windsurf's copies out.
        std::fs::create_dir_all(rig.home.join(".config").join("devin")).unwrap();
        rig.publish(&settings, &snapshot());
        let devin_skill = rig
            .home
            .join(".config")
            .join("devin")
            .join("skills")
            .join(FLUMEN_SKILL);
        assert!(devin_skill.join(MARKER).is_file());
        assert!(!old_skill.exists(), "Windsurf's skill copy is gone");
        assert!(!has_block(&old_rules), "Windsurf's rules block is gone");
        let devin_rules = rig.home.join(".devin").join("global_rules.md");
        assert_eq!(has_block(&devin_rules), had_rules);
        // Disconnect takes out both layouts.
        rig.disconnect(&mut settings, ClientKind::Windsurf);
        assert!(!devin_skill.exists() && !old_skill.exists());
        assert!(!has_block(&devin_rules) && !has_block(&old_rules));
        let _ = std::fs::remove_dir_all(&rig.root);
    }

    #[test]
    fn an_app_another_flumen_set_up_shows_update() {
        let rig = Rig::new("other-exe");
        let mut settings = settings_with(&[(ClientKind::ClaudeCode, WayIn::Command)]);
        rig.publish(&settings, &snapshot());
        assert_eq!(
            rig.client(&settings, ClientKind::ClaudeCode).status,
            ClientStatus::Connected
        );
        // Set up by the Flumen at another path: its files look right, but
        // this one writes nothing into them, so Settings offers Update.
        settings.connected_exe = Some(r"C:\Elsewhere\flumen.exe".into());
        assert_eq!(
            rig.client(&settings, ClientKind::ClaudeCode).status,
            ClientStatus::NeedsUpdate
        );
        settings.connected_exe = std::env::current_exe()
            .ok()
            .map(|exe| exe.to_string_lossy().into_owned());
        assert_eq!(
            rig.client(&settings, ClientKind::ClaudeCode).status,
            ClientStatus::Connected
        );
        let _ = std::fs::remove_dir_all(&rig.root);
    }
}
