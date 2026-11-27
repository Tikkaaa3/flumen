//! `setup`: lays out the user's notes for AI apps, as setup version 1.
//!
//! Without `answers` it gives the four rounds of questions with this PC's
//! names filled in, and `found`: lines from the other AI apps' own files
//! that may be preferences, which Flumen reads itself so the agent doesn't
//! have to. With `answers` it makes every folder's `Index`, the
//! preferences, the project's `Index`, and last the top-level `Index` with
//! its `## Places`, in one call. Nothing is made when any part is refused.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf, Prefix};

use flumen_model::{
    AI_FOLDER, AiScope, BlockKind, FolderId, Layout, PREFERENCES_FOLDER, PageOp, SKILLS_FOLDER,
    SpaceId, parse_markdown,
};
use serde_json::{Map, Value, json};

use super::places::Naming;
use super::{Call, Host, Reply, day_text, keep_after, keep_before, load_visible, text};
use crate::shell::AppLibrary;

/// The setup version the top-level `Index` names on its last line.
const VERSION: u32 = 1;
/// The most of one file `found` reads.
const FILE_BYTES: u64 = 256 * 1024;
/// The longest line `found` keeps.
const LINE_MAX: usize = 200;
/// The most lines `found` keeps from one file, and in all.
const FOUND_PER_FILE: usize = 40;
const FOUND_MAX: usize = 80;
/// The most preferences one setup saves.
const PICKS_MAX: usize = 15;
/// The longest answer line or picked preference.
const ANSWER_MAX: usize = 300;
/// How many lines Always holds, `Preferences/Index`.
const ALWAYS_MAX: usize = flumen_model::ALWAYS_MAX;

/// The other AI apps' files in the home folder, and in the repo.
const HOME_FILES: [&str; 5] = [
    ".claude/CLAUDE.md",
    ".codex/AGENTS.md",
    ".gemini/GEMINI.md",
    ".config/opencode/AGENTS.md",
    ".codeium/windsurf/memories/global_rules.md",
];
const REPO_FILES: [&str; 6] = [
    "CLAUDE.md",
    "AGENTS.md",
    "GEMINI.md",
    ".github/copilot-instructions.md",
    ".cursorrules",
    ".windsurfrules",
];

/// The block Flumen writes into those files, and the one an older Focus
/// wrote before the rename, which `found` skips.
const OURS: [(&str, &str); 2] = [
    (crate::mcp::block::START, crate::mcp::block::END),
    (crate::mcp::block::LEGACY_START, crate::mcp::block::LEGACY_END),
];

pub(super) const NEEDS_EDIT: &str = "Setup makes folders and notes, so this app needs Read & Edit in Flumen, Settings, Local AI; tell the user that";
const NEEDS_OPEN: &str = "Setup needs an AI app that isn't limited to one project; tell the user that, since this connection is strict";

/// What replaces `{found}` in round 4, said in the reply itself.
const FOUND_INTO: &str = "Before you show round 4, replace {found} with the found lines worth keeping (at most 15), numbered, each one short sentence with its place and file, like \"1. Use PowerShell, not bash. -> Always (from .claude/CLAUDE.md)\"";

/// How many items each round has.
const ITEMS: [u8; 4] = [7, 7, 9, 4];

pub(super) async fn setup<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    if !call.settings.notes_access.can_write() {
        return Err(NEEDS_EDIT.into());
    }
    if call.scope.strict {
        return Err(NEEDS_OPEN.into());
    }
    // The top-level and Preferences `Index` notes are read from their text.
    let needed: Vec<SpaceId> = host.lib(|lib| {
        lib.ai_context_notes(&call.scope)
            .into_iter()
            .filter(|note| lib.needs_document(*note))
            .collect()
    });
    for note in needed {
        let _ = host.load(note).await;
    }
    match args.get("answers") {
        None | Some(Value::Null) => rounds(host, call).await,
        Some(answers) => make(host, call, answers).await,
    }
}

/// What this PC and this call name: the repo, the project folder that
/// already shows, today, and the app.
struct Here {
    repo: Option<String>,
    project: Option<String>,
    today: String,
    app: String,
}

fn here<H: Host>(host: &mut H, call: &Call) -> Here {
    let home = host.home();
    let today = day_text(host.today());
    let repo = repo_dir(call, home.as_deref()).and_then(|dir| last_part(&dir));
    let project = host.lib(|lib| lib.ai_project(&call.scope).map(|id| lib.folder_path(id)));
    Here {
        repo,
        project,
        today,
        app: call.client.app_name.clone(),
    }
}

/// The folder the app works in, when it is a local folder that isn't the
/// home folder itself. A network path is never touched: opening one makes
/// Windows sign in to its host.
fn repo_dir(call: &Call, home: Option<&Path>) -> Option<PathBuf> {
    let raw = call.client.cwd.as_deref()?.trim().trim_matches('"');
    let path = PathBuf::from(raw);
    let local = match path.components().next() {
        Some(Component::Prefix(prefix)) => {
            matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        }
        Some(Component::RootDir) => !cfg!(windows),
        _ => false,
    };
    if !local || raw.starts_with("\\\\") || raw.starts_with("//") {
        return None;
    }
    let same = |a: &Path, b: &Path| {
        let key = |p: &Path| {
            p.to_string_lossy()
                .trim_end_matches(['\\', '/'])
                .to_lowercase()
        };
        key(a) == key(b)
    };
    if home.is_some_and(|home| same(home, &path) || path_within(home, &path)) {
        return None;
    }
    if system_folder(&path) || !has_repo_marker(&path) {
        return None;
    }
    Some(path)
}

/// Whether `inner` is a folder that holds `outer`, as `C:\Users` holds
/// the home folder: never a repo.
fn path_within(outer: &Path, inner: &Path) -> bool {
    let key = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let (outer, inner) = (key(outer), key(inner));
    outer.len() > inner.len() && outer.starts_with(&format!("{inner}\\"))
}

/// The files and folders that make a folder a repo or a project.
const REPO_MARKERS: [&str; 22] = [
    ".git",
    ".hg",
    ".svn",
    ".jj",
    "Cargo.toml",
    "package.json",
    "deno.json",
    "pyproject.toml",
    "setup.py",
    "requirements.txt",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "Gemfile",
    "composer.json",
    "CMakeLists.txt",
    "Makefile",
    "mix.exs",
    "pubspec.yaml",
    "Package.swift",
    "project.godot",
];
/// The endings of project files that make a folder a project, as a
/// Visual Studio solution.
const PROJECT_ENDS: [&str; 5] = [".sln", ".csproj", ".fsproj", ".vbproj", ".vcxproj"];

/// Whether `dir` holds a repo marker. Only names are looked at; nothing
/// is opened.
fn has_repo_marker(dir: &Path) -> bool {
    if REPO_MARKERS
        .iter()
        .any(|marker| std::fs::symlink_metadata(dir.join(marker)).is_ok())
    {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.take(500).flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        PROJECT_ENDS.iter().any(|end| name.ends_with(end))
    })
}

/// A folder of the system rather than the user's: a drive's top, Windows
/// and what it holds, Program Files, ProgramData, and the like.
fn system_folder(path: &Path) -> bool {
    let text = path
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase();
    let rest = match text.strip_prefix("\\\\?\\") {
        Some(rest) => rest.to_owned(),
        None => text,
    };
    // Past the drive, as `\windows\system32`.
    let rest = match rest.as_bytes() {
        [_, b':', ..] => rest[2..].to_owned(),
        _ => rest,
    };
    if rest.is_empty() || rest == "\\" {
        return true;
    }
    const SYSTEM: [&str; 9] = [
        "\\windows",
        "\\program files",
        "\\program files (x86)",
        "\\programdata",
        "\\$recycle.bin",
        "\\system volume information",
        "\\recovery",
        "\\users",
        "\\perflogs",
    ];
    if SYSTEM
        .iter()
        .any(|top| rest == *top || (rest.starts_with(&format!("{top}\\")) && *top != "\\users"))
    {
        return true;
    }
    if cfg!(windows) {
        return false;
    }
    const UNIX: [&str; 10] = [
        "\\",
        "\\usr",
        "\\etc",
        "\\bin",
        "\\sbin",
        "\\var",
        "\\opt",
        "\\system",
        "\\library",
        "\\home",
    ];
    UNIX.contains(&rest.as_str())
}

/// Whether `path` and every folder above it are plain files and folders:
/// no link, junction, or other reparse point (a cloud placeholder too),
/// so a read never leaves the folder it names. A network path is never
/// touched.
fn plain_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    if raw.starts_with("\\\\") || raw.starts_with("//") {
        return false;
    }
    if let Some(Component::Prefix(prefix)) = path.components().next()
        && !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    {
        return false;
    }
    path.ancestors()
        .filter(|part| part.parent().is_some())
        .all(|part| match std::fs::symlink_metadata(part) {
            Ok(meta) => !is_link(&meta),
            Err(_) => false,
        })
}

fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn last_part(path: &Path) -> Option<String> {
    let raw = path.to_string_lossy();
    raw.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .map(str::trim)
        .filter(|part| !part.is_empty() && !part.ends_with(':'))
        .map(str::to_owned)
}

// ---------------------------------------------------------------------------
// The rounds.

async fn rounds<H: Host>(host: &mut H, call: &Call) -> Reply {
    let here = here(host, call);
    let home = host.home();
    let repo = repo_dir(call, home.as_deref());
    let mut found = host
        .offload(move || find_preferences(home.as_deref(), repo.as_deref()))
        .await;
    let (done, always) = host.lib(|lib| {
        let context = lib.ai_context(&call.scope);
        let done = context
            .setup_done
            .then(|| root_last_line(lib, &call.scope))
            .flatten();
        (context.setup_done.then_some(done), context.always)
    });
    // What Preferences already holds isn't offered again.
    let saved: Vec<String> = always.iter().map(|line| same_key(line)).collect();
    for (_, lines) in &mut found.files {
        lines.retain(|line| !saved.contains(&same_key(line)));
    }
    found.files.retain(|(_, lines)| !lines.is_empty());
    let rounds = round_texts(&here, !found.files.is_empty());
    let mut out = json!({ "rounds": rounds });
    if !found.files.is_empty() {
        let mut files = Map::new();
        for (source, lines) in found.files {
            files.insert(source, json!(lines));
        }
        out["found"] = Value::Object(files);
        // Round 4 holds `{found}`; an app without the rulebook learns here
        // what goes in its place.
        out["found_into"] = json!(FOUND_INTO);
    }
    if found.more > 0 {
        out["found_more"] = json!(found.more);
    }
    if let Some(last) = done {
        out["setup"] = json!("done");
        if let Some(last) = last {
            out["last"] = json!(last);
        }
    }
    Ok(text(out))
}

/// The top-level `Index`'s last line, which names the setup version and
/// its date.
fn root_last_line(lib: &AppLibrary, scope: &AiScope) -> Option<String> {
    let id = lib.ai_folder_index(None, scope)?;
    let doc = lib.document(id)?;
    doc.iter()
        .map(|(block, _)| block.text().trim().to_owned())
        .filter(|line| !line.is_empty())
        .last()
}

/// The four rounds, each ready to show as one message.
fn round_texts(here: &Here, found: bool) -> [String; 4] {
    let today = &here.today;
    let ask = "Reply \"ok\", or change any line";
    let one = format!(
        "Flumen setup, round 1 of 4: where things go.\n\n\
         1. AI apps' notes go beside yours, in the folders below. (Or all under AI/, apart from Preferences and Skills.)\n\
         2. Top-level folders: Projects, Topics, Preferences, Skills, Archive.\n\
         3. Quick notes (\"note this\", from any topic): one scratch note each, tagged scratch, titled by its first line. You find them under the Scratch filter.\n\
         4. Topic notes (what we learn or look up, not tied to one project): Topics/<topic>/<title>, e.g. Topics/Rust/Error handling.\n\
         5. Preferences: Preferences/Index holds the ones for every task, at most 10 lines. Each other topic gets one note beside it, e.g. Preferences/Git.\n\
         6. Your own skills: Skills/<skill name>, one folder per skill, e.g. Skills/Release.\n\
         7. Finished projects: moved to Archive, e.g. Archive/Old site.\n\n\
         {ask}, e.g. \"2: rename Topics to Notes\"."
    );
    let project = here
        .project
        .clone()
        .or_else(|| here.repo.as_ref().map(|repo| format!("Projects/{repo}")));
    let this = match &project {
        Some(path) => format!("For this repo: {path}."),
        None => "This chat has no repo, so I make no project folder now.".to_owned(),
    };
    let archived = match &project {
        Some(path) => format!("Archive/{}", path.rsplit('/').next().unwrap_or(path)),
        None => "Archive/Old site".to_owned(),
    };
    let two = format!(
        "Flumen setup, round 2 of 4: projects.\n\n\
         1. One folder per project, named after its repo folder: Projects/<repo folder name>. {this}\n\
         2. At the top of it: Index (its rules for AI apps), Roadmap, Architecture, Log.\n\
         3. Folders made when the first note needs one: Plans, Decisions, Research, Diagrams.\n\
         4. Decisions: one numbered page each, e.g. Decisions/0003 Store versions in SQLite.\n\
         5. Roadmap: one page, a heading per milestone, its steps as a checklist, e.g. \"## M2. Sync\" and then \"- [ ] Upload changes\".\n\
         6. Log: one line per change, newest last, e.g. \"- {today}: Saved the sync plan. ({app})\".\n\
         7. A finished project moves whole to Archive, e.g. {archived}.\n\n\
         {ask}.",
        app = here.app,
    );
    let three = format!(
        "Flumen setup, round 3 of 4: names and formats.\n\n\
         1. Titles: a few words, no date, e.g. \"Sync plan\", not \"{today} sync plan v2\".\n\
         2. Dates: {today}.\n\
         3. Notes are written in English, the language you write to me in.\n\
         4. Plan: Goal, Steps (a checklist), Open questions.\n\
         5. Decision: a Status line with its date, then Context, Options, Decision, Consequences.\n\
         6. Research: Question, Findings, Sources (with links).\n\
         7. Diagram: a note space laid out automatically, one idea per diagram.\n\
         8. Topic note: one line on what it is, the key points as a list, then sources.\n\
         9. Quick note: your words as you gave them.\n\n\
         1 to 3 are saved in Preferences/Index, for every AI app. 4 to 9 go in the top-level Index.\n\n\
         {ask}."
    );
    let (five, end) = match found {
        true => (
            "5. Preferences I found in your other AI apps' files. None are saved unless you pick them, e.g. \"5: 1, 3\" or \"5: all\":\n{found}",
            format!("{ask}, e.g. \"5: 1, 3\" or \"5: all, 2 to Always\"."),
        ),
        false => (
            "5. I found no preferences in your other AI apps' files.",
            format!("{ask}."),
        ),
    };
    let four = format!(
        "Flumen setup, round 4 of 4: how AI apps work with your notes.\n\n\
         1. A preference you state (\"always use PowerShell\"): saved at once, and I tell you where.\n\
         2. A preference I notice from your corrections: I ask before I save it.\n\
         3. Plans, decisions, and diagrams I make: saved without asking, and I tell you where.\n\
         4. Your notes: small fixes (a typo, a ticked step) are fine. Bigger changes (rewriting, moving, renaming, trashing) ask first.\n\
         {five}\n\n\
         1 to 4 are saved in Preferences/Index.\n\n\
         {end}"
    );
    [one, two, three, four]
}

// ---------------------------------------------------------------------------
// Preferences in the other AI apps' files.

#[derive(Default, Debug)]
pub(super) struct Found {
    /// Each file that held lines, by how the rounds name it, as
    /// `.claude/CLAUDE.md` or `AGENTS.md in this repo`.
    pub files: Vec<(String, Vec<String>)>,
    /// Lines left out past the most kept.
    pub more: usize,
}

/// The lines in the other AI apps' files that may be preferences.
pub(super) fn find_preferences(home: Option<&Path>, repo: Option<&Path>) -> Found {
    let mut sources: Vec<(String, PathBuf)> = vec![];
    if let Some(home) = home {
        for file in HOME_FILES {
            sources.push((file.to_owned(), join(home, file)));
        }
    }
    if let Some(repo) = repo {
        for file in REPO_FILES {
            sources.push((format!("{file} in this repo"), join(repo, file)));
        }
    }
    let mut found = Found::default();
    let mut seen: Vec<String> = vec![];
    let mut kept = 0;
    for (source, path) in sources {
        let Some(text) = read_small(&path) else {
            continue;
        };
        let mut lines = vec![];
        for line in candidate_lines(&text) {
            let key = same_key(&line);
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            if lines.len() >= FOUND_PER_FILE || kept >= FOUND_MAX {
                found.more += 1;
                continue;
            }
            kept += 1;
            lines.push(line);
        }
        if !lines.is_empty() {
            found.files.push((source, lines));
        }
    }
    found
}

fn join(base: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(base.to_path_buf(), |p, part| p.join(part))
}

fn read_small(path: &Path) -> Option<String> {
    // A link anywhere on the way could lead the read out of the folder.
    if !plain_path(path) || !path.is_file() {
        return None;
    }
    let mut bytes = vec![];
    std::fs::File::open(path)
        .ok()?
        .take(FILE_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The entries of one file that pass the filters: each paragraph or list
/// item as one line, leaving out Flumen's own block, front matter,
/// headings, code, tables, comments, a line that only leads into a list,
/// a line too short or too long, and anything that looks like a secret
/// or an address.
pub(super) fn candidate_lines(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n");
    let mut lines = text.lines().peekable();
    // Front matter.
    if lines.peek().is_some_and(|line| line.trim() == "---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
        }
    }
    let mut entries: Vec<String> = vec![];
    let mut current: Option<String> = None;
    // The open fence's mark and length: only a fence of the same mark,
    // at least as long, closes it, so a ```` fence may hold a ``` one.
    let mut fence: Option<(char, usize)> = None;
    let (mut ours, mut comment): (Option<&str>, bool) = (None, false);
    let flush = |current: &mut Option<String>, entries: &mut Vec<String>| {
        if let Some(entry) = current.take() {
            entries.push(entry);
        }
    };
    for raw in lines {
        let line = raw.trim();
        let lower = line.to_lowercase();
        if let Some(end) = ours {
            if lower.contains(end) {
                ours = None;
            }
            continue;
        }
        if let Some(&(_, end)) = OURS.iter().find(|(start, _)| lower.contains(start)) {
            flush(&mut current, &mut entries);
            ours = (!lower.contains(end)).then_some(end);
            continue;
        }
        let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'));
        let run = mark.map_or(0, |mark| line.chars().take_while(|c| *c == mark).count());
        match (fence, mark) {
            (None, Some(mark)) if run >= 3 => {
                flush(&mut current, &mut entries);
                fence = Some((mark, run));
                continue;
            }
            (Some((open, len)), Some(mark))
                if mark == open
                    && run >= len
                    && line[run * mark.len_utf8()..].trim().is_empty() =>
            {
                fence = None;
                continue;
            }
            (Some(_), _) => continue,
            _ => {}
        }
        if comment {
            if line.contains("-->") {
                comment = false;
            }
            continue;
        }
        if line.starts_with("<!--") {
            flush(&mut current, &mut entries);
            comment = !line.contains("-->");
            continue;
        }
        if line.is_empty() || line.starts_with('#') || line.starts_with('|') {
            flush(&mut current, &mut entries);
            continue;
        }
        let line = line.trim_start_matches('>').trim();
        match list_item(line) {
            Some(item) => {
                flush(&mut current, &mut entries);
                current = Some(item.to_owned());
            }
            None => match &mut current {
                Some(entry) => {
                    entry.push(' ');
                    entry.push_str(line);
                }
                None => current = Some(line.to_owned()),
            },
        }
    }
    flush(&mut current, &mut entries);
    entries
        .into_iter()
        .map(|entry| entry.trim().to_owned())
        .filter(|entry| keeps(entry))
        .collect()
}

/// A list item's text without its mark: `- `, `* `, `+ `, `1. `, `1) `,
/// and a checkbox.
fn list_item(line: &str) -> Option<&str> {
    let rest = ["- ", "* ", "+ "]
        .iter()
        .find_map(|mark| line.strip_prefix(mark))
        .or_else(|| {
            let digits = line.chars().take_while(char::is_ascii_digit).count();
            (digits > 0 && digits < 4)
                .then(|| &line[digits..])
                .and_then(|rest| rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")))
        })?;
    let rest = rest.trim_start();
    Some(
        ["[ ] ", "[x] ", "[X] "]
            .iter()
            .find_map(|mark| rest.strip_prefix(mark))
            .unwrap_or(rest),
    )
}

fn keeps(entry: &str) -> bool {
    let words = entry.split_whitespace().count();
    entry.chars().count() <= LINE_MAX
        && words >= 3
        && !entry.ends_with(':')
        && !secret_or_address(entry)
}

/// Whether `entry` names a key, token, password, or secret, or holds an
/// email address, a web or network address, a known kind of key, or a
/// long code that may be a key. In doubt the whole line is left out: a
/// preference lost costs the user one line, a secret kept costs more.
pub(super) fn secret_or_address(entry: &str) -> bool {
    let lower = entry.to_lowercase();
    if lower.contains("://") || lower.contains("www.") || lower.contains("mailto:") {
        return true;
    }
    names_a_secret(entry) || holds_email(entry) || holds_key(entry) || holds_host(entry)
}

/// The words that say a line holds a secret, whole or as a part of a
/// word: `api_key`, `auth-token`, `accessToken`, `secretKey`.
const SECRET_WORDS: [&str; 19] = [
    "key",
    "keys",
    "apikey",
    "token",
    "tokens",
    "password",
    "passwords",
    "passwd",
    "pwd",
    "passphrase",
    "secret",
    "secrets",
    "credential",
    "credentials",
    "email",
    "e-mail",
    "pat",
    "bearer",
    "otp",
];

/// Words that are a secret only with a value after them: "PIN 4821",
/// "pass: hunter2", but not "tests pass" or "pin the versions".
const VALUE_WORDS: [&str; 3] = ["pin", "pass", "passcode"];

fn names_a_secret(entry: &str) -> bool {
    let tokens: Vec<&str> = entry.split_whitespace().collect();
    for (ix, token) in tokens.iter().enumerate() {
        let words = token.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'));
        for word in words.filter(|word| !word.is_empty()) {
            let whole = word.trim_matches('-').to_lowercase();
            let parts = word_parts(word);
            if SECRET_WORDS.contains(&whole.as_str())
                || parts
                    .iter()
                    .any(|part| SECRET_WORDS.contains(&part.as_str()))
            {
                return true;
            }
            if VALUE_WORDS.contains(&whole.as_str()) && value_after(token, &tokens[ix + 1..]) {
                return true;
            }
        }
    }
    false
}

/// A word's parts: split at `_` and `-`, and where camelCase starts a new
/// word, each lowercased. `accessToken` is `access` and `token`, `APIKey`
/// is `api` and `key`.
fn word_parts(word: &str) -> Vec<String> {
    let mut parts = vec![];
    for piece in word.split(['_', '-']).filter(|piece| !piece.is_empty()) {
        let chars: Vec<char> = piece.chars().collect();
        let mut start = 0;
        for at in 1..chars.len() {
            let (before, here) = (chars[at - 1], chars[at]);
            let next_lower = chars.get(at + 1).is_some_and(|c| c.is_lowercase());
            let starts = here.is_uppercase()
                && (before.is_lowercase()
                    || before.is_ascii_digit()
                    || (before.is_uppercase() && next_lower));
            if starts {
                parts.push(chars[start..at].iter().collect::<String>().to_lowercase());
                start = at;
            }
        }
        parts.push(chars[start..].iter().collect::<String>().to_lowercase());
    }
    parts
}

/// Whether a value follows a word such as "pin" in `token` (`pin:4821`,
/// `pass=x`) or in the tokens after it, past "is", ":", and "=": one that
/// holds a digit or a mark, not a plain word.
fn value_after(token: &str, rest: &[&str]) -> bool {
    if let Some(at) = token.find([':', '=']) {
        let value = token[at + 1..].trim_end_matches(['.', ',', ';', ')']);
        if !value.is_empty() {
            return true;
        }
    }
    let next = rest
        .iter()
        .find(|word| !matches!(word.to_ascii_lowercase().as_str(), "is" | ":" | "=" | "-"));
    next.is_some_and(|word| {
        let word = word.trim_end_matches(['.', ',', ';', ')', '!', '?']);
        !word.is_empty() && !word.chars().all(char::is_alphabetic)
    })
}

/// Whether any `@` in `entry` is an email address's: a letter or digit
/// before it, and a domain with a dot after it. `@reviewer` isn't one.
fn holds_email(entry: &str) -> bool {
    entry.match_indices('@').any(|(at, _)| {
        let (before, after) = (&entry[..at], &entry[at + 1..]);
        let user = before
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        let domain: String = after
            .chars()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '.' | '-'))
            .collect();
        let domain = domain.trim_end_matches('.');
        user && domain.contains('.') && !domain.starts_with('.')
    })
}

/// The starts of keys that services hand out, each with how many key
/// characters follow it at least.
const KEY_PREFIXES: [(&str, usize); 17] = [
    ("AKIA", 16),
    ("ASIA", 16),
    ("ghp_", 8),
    ("gho_", 8),
    ("ghu_", 8),
    ("ghs_", 8),
    ("ghr_", 8),
    ("github_pat_", 8),
    ("glpat-", 8),
    ("sk-", 8),
    ("sk_live_", 8),
    ("sk_test_", 8),
    ("rk_live_", 8),
    ("xox", 8),
    ("AIza", 12),
    ("eyJ", 12),
    ("npm_", 12),
];

/// Whether `entry` holds a key: one that starts as a service's keys do,
/// or a long run of letters and digits (with `/`, `+`, and `=` inside, as
/// base64 has) such as a key pasted in.
fn holds_key(entry: &str) -> bool {
    let key_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '+' | '=');
    let runs = entry
        .split(|c: char| !key_char(c))
        .filter(|run| !run.is_empty());
    for run in runs {
        for word in run.split('/').chain([run]) {
            let word = word.trim_matches(['-', '=', '+']);
            if KEY_PREFIXES.iter().any(|(prefix, min)| {
                word.strip_prefix(prefix)
                    .is_some_and(|rest| rest.len() >= *min && rest.chars().all(key_char))
            }) {
                return true;
            }
        }
        let run = run.trim_matches(['-', '/']);
        let has = |test: fn(&char) -> bool| run.chars().any(|c| test(&c));
        let long = run.len() >= 24 && has(char::is_ascii_digit) && has(char::is_ascii_alphabetic);
        // A path such as `src/mcp/tools2/tests` is lowercase; a key with
        // `/` in it, as an AWS secret has, mixes cases or has `+` or `=`.
        let path_like = run.contains('/')
            && !run.contains(['+', '='])
            && !(has(char::is_ascii_uppercase) && has(char::is_ascii_lowercase));
        if long && !path_like {
            return true;
        }
        // A long base64 run: mixed case and `+`, `/`, or `=`.
        if run.len() >= 32
            && run.contains(['+', '/', '='])
            && has(char::is_ascii_uppercase)
            && has(char::is_ascii_lowercase)
        {
            return true;
        }
    }
    false
}

/// The endings of addresses that are hosts even without a path after
/// them, as `admin.acme-internal.com`.
const HOST_ENDS: [&str; 16] = [
    "com", "net", "org", "io", "dev", "app", "ai", "co", "cloud", "internal", "local", "lan",
    "corp", "intra", "intranet", "home",
];

/// Whether `entry` holds a network address: an IPv4 address, or a host
/// such as `admin.acme-internal.com/panel` or `build.example:8080`.
fn holds_host(entry: &str) -> bool {
    entry.split_whitespace().any(|token| {
        let token = token.trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '*'
            )
        });
        let token = token.trim_end_matches(['.', ':', '!', '?']);
        let (host, after) = match token.find(['/', ':']) {
            Some(at) => (&token[..at], &token[at..]),
            None => (token, ""),
        };
        let labels: Vec<&str> = host.split('.').collect();
        if labels.len() < 2
            || labels.iter().any(|label| {
                label.is_empty() || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            })
        {
            return false;
        }
        if labels.len() == 4 && labels.iter().all(|label| label.parse::<u8>().is_ok()) {
            return true;
        }
        let end = labels[labels.len() - 1].to_ascii_lowercase();
        if !(2..=24).contains(&end.len()) || !end.chars().all(|c| c.is_ascii_alphabetic()) {
            return false;
        }
        let path = after.starts_with('/') && after.len() > 1;
        let port = after
            .strip_prefix(':')
            .is_some_and(|port| port.chars().next().is_some_and(|c| c.is_ascii_digit()));
        path || port || (labels.len() >= 3 && HOST_ENDS.contains(&end.as_str()))
    })
}

/// A line as two lines that say the same compare: lowercase, without its
/// list mark, the dated source in brackets at its end, and punctuation.
fn same_key(line: &str) -> String {
    let line = line.trim();
    let line = list_item(line).unwrap_or(line);
    let line = match line.rfind(" (") {
        Some(at) if line.ends_with(')') => &line[..at],
        _ => line,
    };
    line.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

// ---------------------------------------------------------------------------
// The answers.

/// Where a picked preference goes.
#[derive(Clone, PartialEq, Eq, Debug)]
enum To {
    Always,
    Topic(String),
    Project,
}

#[derive(Clone, Debug)]
struct Pick {
    text: String,
    to: To,
    from: Option<String>,
}

#[derive(Default, Debug)]
struct Answers {
    /// Each changed line by round and item.
    lines: BTreeMap<(u8, u8), String>,
    picks: Vec<Pick>,
    about: Option<String>,
}

impl Answers {
    fn line(&self, round: u8, item: u8) -> Option<&str> {
        self.lines.get(&(round, item)).map(String::as_str)
    }
}

const ANSWERS_HELP: &str = "give the changed lines by round and item, like {\"1.2\": \"Top-level folders: Projects, Notes, Preferences, Skills, Archive.\"}, with picks and about; {} takes the defaults";

fn parse_answers(raw: &Value) -> Result<Answers, String> {
    let Some(fields) = raw.as_object() else {
        return Err(format!("answers: {ANSWERS_HELP}"));
    };
    let mut answers = Answers::default();
    for (key, value) in fields {
        match key.as_str() {
            "picks" => answers.picks = parse_picks(value)?,
            "about" => {
                let about = one_line_answer("answers.about", value)?;
                answers.about = Some(about);
            }
            _ => {
                let at = line_key(key).ok_or_else(|| {
                    if key == "4.5" {
                        "answers.4.5: the preferences the user picked go in picks, like \"picks\": [{\"text\": \"Use PowerShell, not bash.\", \"to\": \"always\", \"from\": \".claude/CLAUDE.md\"}]".to_owned()
                    } else {
                        format!(
                            "answers: {key:?} isn't a line; rounds 1 and 2 have items 1 to 7, round 3 has 1 to 9, round 4 has 1 to 4; {ANSWERS_HELP}"
                        )
                    }
                })?;
                let line = one_line_answer(&format!("answers.{key}"), value)?;
                answers.lines.insert(at, line);
            }
        }
    }
    Ok(answers)
}

/// `"1.2"` as (1, 2), when round 1 has an item 2.
fn line_key(key: &str) -> Option<(u8, u8)> {
    let (round, item) = key.trim().split_once('.')?;
    let (round, item) = (round.parse::<u8>().ok()?, item.parse::<u8>().ok()?);
    let items = *ITEMS.get(usize::from(round).checked_sub(1)?)?;
    (item >= 1 && item <= items).then_some((round, item))
}

fn one_line_answer(field: &str, value: &Value) -> Result<String, String> {
    let Some(text) = value.as_str() else {
        return Err(format!(
            "{field}: give the line as text, as the user wants it said to AI apps"
        ));
    };
    let text = text.trim();
    if text.is_empty() {
        return Err(format!(
            "{field}: it is empty; leave a line out to keep its default"
        ));
    }
    if text.contains('\n') {
        return Err(format!("{field}: give one line, without line breaks"));
    }
    if text.chars().count() > ANSWER_MAX {
        return Err(format!(
            "{field}: it is longer than {ANSWER_MAX} characters; say it shorter"
        ));
    }
    Ok(text.to_owned())
}

fn parse_picks(value: &Value) -> Result<Vec<Pick>, String> {
    let example = "like [{\"text\": \"Use PowerShell, not bash.\", \"to\": \"always\", \"from\": \".claude/CLAUDE.md\"}]";
    let Some(items) = value.as_array() else {
        return Err(format!("answers.picks: give a list, {example}"));
    };
    if items.len() > PICKS_MAX {
        return Err(format!(
            "answers.picks: {} picked, and setup saves at most {PICKS_MAX}; ask the user which to leave out",
            items.len()
        ));
    }
    let mut picks = vec![];
    for (ix, item) in items.iter().enumerate() {
        let field = format!("answers.picks[{ix}]");
        let Some(fields) = item.as_object() else {
            return Err(format!("{field}: give an object, {example}"));
        };
        if let Some(stray) = fields
            .keys()
            .find(|key| !["text", "to", "from"].contains(&key.as_str()))
        {
            return Err(format!(
                "{field}: unknown field {stray:?}; a pick has text, to, and from"
            ));
        }
        let text = one_line_answer(
            &format!("{field}.text"),
            fields.get("text").unwrap_or(&Value::Null),
        )?;
        let to = fields.get("to").and_then(Value::as_str).unwrap_or_default();
        let to = parse_to(to).ok_or_else(|| {
            format!(
                "{field}.to: {to:?} isn't a place; give \"always\", \"topic:Git\", or \"project\""
            )
        })?;
        let from = match fields.get("from") {
            None | Some(Value::Null) => None,
            Some(from) => Some(one_line_answer(&format!("{field}.from"), from)?),
        };
        picks.push(Pick { text, to, from });
    }
    Ok(picks)
}

fn parse_to(raw: &str) -> Option<To> {
    let raw = raw.trim();
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "always" | "preferences/index" => return Some(To::Always),
        "project" => return Some(To::Project),
        _ => {}
    }
    let topic = ["topic:", "preferences/"]
        .iter()
        .find_map(|prefix| lower.starts_with(prefix).then(|| &raw[prefix.len()..]))?;
    let topic = flumen_model::folder_name(topic.trim())?;
    (!topic.eq_ignore_ascii_case(flumen_model::INDEX_TITLE)).then_some(To::Topic(topic))
}

// ---------------------------------------------------------------------------
// The layout the answers give.

#[derive(Debug)]
struct Plan {
    under_ai: bool,
    projects: String,
    topics: String,
    archive: String,
    /// `None` is scratch notes.
    quick: Option<String>,
    /// The project folder's path, when there is one.
    project: Option<String>,
    /// The pages at the top of a project: Index, Roadmap, Architecture,
    /// Log.
    pages: [String; 4],
    /// Plans, Decisions, Research, Diagrams.
    folders: [String; 4],
    naming: Naming,
    /// The example decision title, as `0003 Store versions in SQLite`.
    decision: String,
    date: String,
    language: String,
}

impl Plan {
    /// A top-level folder of the layout, under `AI/` when the user picked
    /// that.
    fn top(&self, name: &str) -> String {
        match self.under_ai {
            true => format!("{AI_FOLDER}/{name}"),
            false => name.to_owned(),
        }
    }

    fn projects(&self) -> String {
        self.top(&self.projects)
    }

    fn topics(&self) -> String {
        self.top(&self.topics)
    }

    fn archive(&self) -> String {
        self.top(&self.archive)
    }

    /// The project an example names: this one's, or a made-up one.
    fn example_project(&self) -> String {
        self.project
            .as_deref()
            .and_then(|path| path.rsplit('/').next())
            .unwrap_or("Orbit")
            .to_owned()
    }
}

fn plan(answers: &Answers, here: &Here) -> Result<Plan, String> {
    let mut plan = Plan {
        under_ai: false,
        projects: "Projects".into(),
        topics: "Topics".into(),
        archive: "Archive".into(),
        quick: None,
        project: None,
        pages: ["Index", "Roadmap", "Architecture", "Log"].map(str::to_owned),
        folders: ["Plans", "Decisions", "Research", "Diagrams"].map(str::to_owned),
        naming: Naming::default(),
        decision: "0003 Store versions in SQLite".into(),
        date: here.today.clone(),
        language: "English".into(),
    };
    if let Some(line) = answers.line(1, 1) {
        let lower = line.to_lowercase();
        plan.under_ai = lower.contains("under ai") && !lower.contains("beside");
    }
    if let Some(line) = answers.line(1, 2) {
        let [projects, topics, archive] = top_folders(line, &plan)?;
        (plan.projects, plan.topics, plan.archive) = (projects, topics, archive);
    }
    if let Some(line) = answers.line(1, 3) {
        plan.quick = quick_notes(line)?;
    }
    plan.project = match answers.line(2, 1) {
        Some(line) => project_line(line, &plan)?,
        None => here.project.clone().or_else(|| {
            here.repo
                .as_ref()
                .map(|repo| format!("{}/{repo}", plan.projects()))
        }),
    };
    if let Some(line) = answers.line(2, 2) {
        plan.pages = four(
            "answers.2.2",
            line,
            "At the top of it: Index, Roadmap, Architecture, Log.",
        )?;
        if !plan.pages[0].eq_ignore_ascii_case(flumen_model::INDEX_TITLE) {
            return Err("answers.2.2: the first page is the project's Index, which Flumen reads by that name; give the line like \"At the top of it: Index, Plan, Architecture, Changes.\"".into());
        }
    }
    if let Some(line) = answers.line(2, 3) {
        plan.folders = four(
            "answers.2.3",
            line,
            "Folders made when the first note needs one: Plans, Decisions, Research, Diagrams.",
        )?;
    }
    if let Some(line) = answers.line(2, 4) {
        let example = after_example(line);
        let example = example.rsplit('/').next().unwrap_or(example).trim();
        plan.naming = Naming::from_example(example).ok_or_else(|| {
            "answers.2.4: give an example with its number, like \"Decisions: one numbered page each, e.g. Decisions/D-0003 Store versions in SQLite.\"".to_owned()
        })?;
        plan.decision = example.to_owned();
    }
    if let Some(line) = answers.line(3, 2) {
        plan.date = date_line(line)?;
    }
    if let Some(line) = answers.line(3, 3) {
        plan.language = language_line(line)?;
    }
    Ok(plan)
}

/// The names of a list line: what follows its colon, split at commas and
/// "and", each without what is in brackets and without end marks.
fn list_names(line: &str) -> Vec<String> {
    let list = line.split_once(':').map_or(line, |(_, rest)| rest);
    let mut names = vec![];
    for part in list.split([',', ';']) {
        for part in part.split(" and ") {
            let mut name = part.trim().to_owned();
            if let Some(open) = name.find(" (") {
                name.truncate(open);
            }
            let name = name
                .trim()
                .trim_start_matches("and ")
                .trim_end_matches(['.', '!'])
                .trim()
                .trim_end_matches('/');
            if !name.is_empty() {
                names.push(name.to_owned());
            }
        }
    }
    names
}

/// Projects, Topics, and Archive from line 1.2: the five folders as a
/// list, or renames like "rename Topics to Notes".
fn top_folders(line: &str, plan: &Plan) -> Result<[String; 3], String> {
    let fixed = |name: &str| {
        name.eq_ignore_ascii_case(PREFERENCES_FOLDER) || name.eq_ignore_ascii_case(SKILLS_FOLDER)
    };
    let keep = "Preferences and Skills keep their names, since Flumen reads them by name";
    let mut names = [
        plan.projects.clone(),
        plan.topics.clone(),
        plan.archive.clone(),
    ];
    let lower = line.to_lowercase();
    if !line.contains(':') && (lower.contains(" to ") || line.contains("->")) {
        for part in line.split([',', ';']).flat_map(|part| part.split(" and ")) {
            let part = part.trim();
            let part = part
                .strip_prefix("rename ")
                .or_else(|| part.strip_prefix("Rename "))
                .unwrap_or(part);
            let Some((from, to)) = part.split_once(" to ").or_else(|| part.split_once("->")) else {
                continue;
            };
            let (from, to) = (from.trim(), clean_name(to));
            if fixed(from) {
                return Err(format!(
                    "answers.1.2: {keep}; rename only Projects, Topics, or Archive"
                ));
            }
            let slot = names
                .iter()
                .position(|name| name.eq_ignore_ascii_case(from))
                .ok_or_else(|| {
                    format!("answers.1.2: {from:?} isn't one of the folders; rename Projects, Topics, or Archive, like \"rename Topics to Notes\"")
                })?;
            names[slot] = to.ok_or_else(|| format!("answers.1.2: give {from} a new name"))?;
        }
        return Ok(names);
    }
    let listed: Vec<String> = list_names(line)
        .into_iter()
        .filter(|name| !fixed(name))
        .collect();
    let [projects, topics, archive] = listed.as_slice() else {
        return Err(format!(
            "answers.1.2: give the five top-level folders in order, like \"Top-level folders: Projects, Notes, Preferences, Skills, Archive.\"; {keep}"
        ));
    };
    for (slot, name) in [projects, topics, archive].into_iter().enumerate() {
        names[slot] =
            clean_name(name).ok_or_else(|| format!("answers.1.2: {name:?} isn't a folder name"))?;
    }
    Ok(names)
}

/// A folder name as a user gives it: one part, without quotes and end
/// marks.
fn clean_name(raw: &str) -> Option<String> {
    let name = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '“' | '”' | '`'))
        .trim_end_matches(['.', '!', '/'])
        .trim();
    flumen_model::folder_name(name)
}

/// Where quick notes go from line 1.3: scratch notes, or the folder it
/// names with a slash.
fn quick_notes(line: &str) -> Result<Option<String>, String> {
    if line.to_lowercase().contains("scratch") {
        return Ok(None);
    }
    let folder = line
        .split_whitespace()
        .find(|word| word.trim_end_matches(['.', ',']).ends_with('/'))
        .map(|word| word.trim_end_matches(['.', ',']).trim_end_matches('/'))
        .and_then(clean_name);
    match folder {
        Some(folder) => Ok(Some(folder)),
        None => Err("answers.1.3: name the folder with a slash, like \"Quick notes: one note each in Inbox/, titled by its first line.\", or keep scratch notes".into()),
    }
}

/// The project folder from line 2.1: the path or name it gives, or none.
fn project_line(line: &str, plan: &Plan) -> Result<Option<String>, String> {
    let lower = line.to_lowercase();
    if lower.contains("no project") || lower.contains("no repo") {
        return Ok(None);
    }
    let named = match line.rfind('/') {
        Some(at) => &line[at + 1..],
        None => line.rsplit(':').next().unwrap_or(line),
    };
    let name = clean_name(named).ok_or_else(|| {
        format!(
            "answers.2.1: name the project folder, like \"For this repo: {}/Orbit.\"",
            plan.projects()
        )
    })?;
    Ok(Some(format!("{}/{name}", plan.projects())))
}

fn four(field: &str, line: &str, example: &str) -> Result<[String; 4], String> {
    let names: Vec<String> = list_names(line)
        .iter()
        .filter_map(|name| clean_name(name))
        .collect();
    names
        .try_into()
        .map_err(|_| format!("{field}: give the four names in order, like {example:?}"))
}

/// What follows "e.g." in a line, else its colon. Offsets found in the
/// lowercased line slice the line itself, so only ASCII is lowercased:
/// `to_lowercase` changes the length of letters such as `İ`.
fn after_example(line: &str) -> &str {
    let lower = line.to_ascii_lowercase();
    match lower.find("e.g.") {
        Some(at) => line[at + 4..].trim(),
        None => line.split_once(':').map_or(line, |(_, rest)| rest).trim(),
    }
    .trim_end_matches('.')
}

/// The date example from line 3.2: "Dates: 27.11.2026." or "Write dates
/// like 27 Nov 2026."
fn date_line(line: &str) -> Result<String, String> {
    let lower = line.to_ascii_lowercase();
    let date = match lower.find(" like ") {
        Some(at) => &line[at + 6..],
        None => line.split_once(':').map_or(line, |(_, rest)| rest),
    };
    let date = date.trim().trim_end_matches(['.', ';']).trim();
    match date.chars().any(|c| c.is_ascii_digit()) {
        true => Ok(date.to_owned()),
        false => Err("answers.3.2: give an example date, like \"Dates: 27.11.2026.\"".into()),
    }
}

/// The language from line 3.3: "Notes are written in German." or "Write
/// notes in German."
fn language_line(line: &str) -> Result<String, String> {
    let lower = line.to_ascii_lowercase();
    let start = lower
        .find(" in ")
        .map(|at| at + 4)
        .or_else(|| line.find(':').map(|at| at + 1))
        .unwrap_or(0);
    let language = line[start..]
        .split([',', '.', ';', '('])
        .next()
        .unwrap_or_default()
        .trim();
    match !language.is_empty() && language.split_whitespace().count() <= 4 {
        true => Ok(language.to_owned()),
        false => {
            Err("answers.3.3: name the language, like \"Notes are written in German.\"".into())
        }
    }
}

/// A changed line as an `Index` or Preferences line: its text as the user
/// wants it said, without a number or list mark the agent kept.
fn said(line: &str) -> String {
    let line = line.trim();
    let line = list_item(line).unwrap_or(line);
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let line = match digits {
        1 | 2 => line[digits..].strip_prefix(": ").unwrap_or(line),
        _ => line,
    };
    format!("- {}", line.trim())
}

// ---------------------------------------------------------------------------
// What setup writes.

/// One note setup writes: where, its title, its text, and the list lines
/// to add when it is there already.
struct Note {
    folder: Option<String>,
    title: String,
    markdown: String,
    /// Lines added to the note when it exists; none keeps it as it is.
    add: Vec<String>,
}

impl Note {
    fn path(&self) -> String {
        match &self.folder {
            Some(folder) => format!("{folder}/{}", self.title),
            None => self.title.clone(),
        }
    }
}

fn index(folder: String, line: String) -> Note {
    Note {
        folder: Some(folder),
        title: "Index".into(),
        markdown: line,
        add: vec![],
    }
}

/// The lines setup itself saves in `Preferences/Index`, from rounds 3 and
/// 4.
fn setup_preferences(answers: &Answers, plan: &Plan) -> Vec<String> {
    let mut lines = vec![
        answers.line(3, 1).map_or_else(
            || "- Give notes short titles: a few words, no date, e.g. \"Sync plan\".".to_owned(),
            said,
        ),
        format!("- Write dates like {}.", plan.date),
        format!("- Write notes in {}.", plan.language),
    ];
    match (answers.line(4, 1), answers.line(4, 2)) {
        (None, None) => lines.push(
            "- Save a preference I state and tell me where; ask before you save one you noticed from my corrections.".into(),
        ),
        (one, two) => {
            lines.push(one.map_or_else(
                || "- Save a preference I state, and tell me where.".to_owned(),
                said,
            ));
            lines.push(two.map_or_else(
                || "- Ask before you save a preference you noticed from my corrections.".to_owned(),
                said,
            ));
        }
    }
    lines.push(answers.line(4, 3).map_or_else(
        || "- Save plans, decisions, and diagrams without asking, and tell me where.".to_owned(),
        said,
    ));
    lines.push(answers.line(4, 4).map_or_else(
        || "- Small fixes to my notes are fine; ask before you rewrite, move, rename, or trash one.".to_owned(),
        said,
    ));
    lines
}

fn dated(line: &str, today: &str, from: Option<&str>) -> String {
    let line = match line.starts_with("- ") {
        true => line.to_owned(),
        false => format!("- {line}"),
    };
    match from {
        None => format!("{line} ({today}, Flumen setup)"),
        Some(from) => format!("{line} ({today}, from {from})"),
    }
}

fn pick_from(pick: &Pick) -> &str {
    pick.from.as_deref().unwrap_or("another AI app's file")
}

/// The top-level `Index`: the answers of rounds 1 and 2, the formats of
/// round 3, and `## Places`, which Flumen reads.
fn root_index(answers: &Answers, plan: &Plan, today: &str) -> String {
    let (p, t, a) = (plan.projects(), plan.topics(), plan.archive());
    let or = |round: u8, item: u8, default: String| answers.line(round, item).map_or(default, said);
    let mut out = vec![
        "How my notes are laid out for AI apps. Read this before you save a note.".to_owned(),
        String::new(),
        "## Where notes go".into(),
        match plan.under_ai {
            true => format!(
                "- Put your notes under {AI_FOLDER}/, in {p}, {t}, and {a}; Preferences and Skills stay at the top level."
            ),
            false => "- Put your notes beside mine, in the folders below.".into(),
        },
        format!(
            "- Projects: one folder per project in {p}, named after its repo folder, e.g. {p}/{}.",
            plan.example_project()
        ),
        or(1, 4, format!("- Topic notes: one folder per topic in {t}, e.g. {t}/Rust/Error handling.")),
        match &plan.quick {
            None => "- Quick notes (\"note this\"): a scratch note at the top level, tagged scratch, titled by its first line.".into(),
            Some(folder) => format!("- Quick notes (\"note this\"): one note each in {folder}, titled by its first line."),
        },
        or(1, 5, "- Preferences: Preferences/Index for every task, at most 10 lines, and one note per topic beside it.".into()),
        or(1, 6, "- Skills: one folder per skill in Skills, e.g. Skills/Release.".into()),
        or(1, 7, format!("- Finished projects: moved whole to {a}, e.g. {a}/Old site.")),
        String::new(),
        "## Projects".into(),
        format!("- At the top of a project folder: {}.", plan.pages.join(", ")),
        format!(
            "- {}, {}, {}, and {} are folders made when the first note needs one.",
            plan.folders[0], plan.folders[1], plan.folders[2], plan.folders[3]
        ),
        format!(
            "- Decisions: one numbered page each, e.g. {}/{}.",
            plan.folders[1], plan.decision
        ),
        or(2, 5, format!("- {}: one page, a heading per milestone, its steps as a checklist.", plan.pages[1])),
        or(2, 6, format!("- {}: one line per change, newest last: the date, what changed, and which app.", plan.pages[3])),
    ];
    if let Some(line) = answers.line(2, 7) {
        out.push(said(line));
    }
    out.extend([String::new(), "## Kinds of notes".into()]);
    let kinds = [
        "- Plan: Goal, Steps (a checklist), Open questions.",
        "- Decision: a Status line with its date, then Context, Options, Decision, Consequences.",
        "- Research: Question, Findings, Sources (with links).",
        "- Diagram: a note space laid out automatically, one idea per diagram.",
        "- Topic note: one line on what it is, the key points as a list, then sources.",
        "- Quick note: my words as I gave them.",
    ];
    for (item, default) in (4..=9).zip(kinds) {
        out.push(or(3, item, default.into()));
    }
    let first = Naming {
        first: 1,
        ..plan.naming.clone()
    };
    out.extend([
        String::new(),
        "## Places".into(),
        format!("- Projects: {p}"),
        format!("- Topics: {t}"),
        format!("- Archive: {a}"),
        format!(
            "- Quick notes: {}",
            plan.quick.as_deref().unwrap_or("scratch")
        ),
        format!("- In a project: {}", plan.pages.join(", ")),
        format!("- Plans: {}", plan.folders[0]),
        format!(
            "- Decisions: {}, named {}",
            plan.folders[1],
            first.title(1, "Title")
        ),
        format!("- Research: {}", plan.folders[2]),
        format!("- Diagrams: {}", plan.folders[3]),
        String::new(),
        "Titles, dates, language, and how to work with me are in Preferences/Index.".into(),
        String::new(),
        format!("Flumen setup {VERSION}, {today}."),
    ]);
    out.join("\n")
}

/// Every note setup writes, in the order it writes them: the folders'
/// `Index` notes, `Preferences/Index`, a note per topic, the project's
/// `Index`, and last the top-level `Index`, which marks setup as done.
/// The Always lines `Preferences/Index` holds before setup runs.
#[derive(Default)]
struct Saved {
    /// Each as `same_key` gives it, at most [`ALWAYS_MAX`].
    keys: Vec<String>,
    /// It holds more than [`ALWAYS_MAX`].
    more: bool,
}

fn saved_always(lib: &AppLibrary, scope: &AiScope) -> Saved {
    let context = lib.ai_context(scope);
    Saved {
        keys: context.always.iter().map(|line| same_key(line)).collect(),
        more: context.always_truncated,
    }
}

fn notes(answers: &Answers, plan: &Plan, today: &str, saved: &Saved) -> Result<Vec<Note>, String> {
    let mut notes = vec![
        index(
            plan.projects(),
            format!(
                "One folder per project, named after its repo folder, e.g. {}/{}. Each project has its own Index.",
                plan.projects(),
                plan.example_project()
            ),
        ),
        index(
            plan.topics(),
            format!(
                "Topic notes, one folder per topic, e.g. {}/Rust. A note tied to one project goes in that project's folder instead.",
                plan.topics()
            ),
        ),
        index(
            SKILLS_FOLDER.into(),
            "The user's own skills, one folder per skill. A skill folder's Index is the skill, and its first line says when to use it.".into(),
        ),
        index(
            plan.archive(),
            "Finished projects, moved here whole. Read them only when the user asks about an old project.".into(),
        ),
    ];
    let mut always: Vec<String> = setup_preferences(answers, plan)
        .iter()
        .map(|line| dated(line, today, None))
        .collect();
    let own = always.len();
    let mut topics: Vec<(String, Vec<String>)> = vec![];
    let mut project: Vec<String> = vec![];
    for (ix, pick) in answers.picks.iter().enumerate() {
        let line = dated(&pick.text, today, Some(pick_from(pick)));
        match &pick.to {
            To::Always => always.push(line),
            To::Topic(topic) => match topics
                .iter_mut()
                .find(|(name, _)| name.eq_ignore_ascii_case(topic))
            {
                Some((_, lines)) => lines.push(line),
                None => topics.push((topic.clone(), vec![line])),
            },
            To::Project if plan.project.is_none() => {
                return Err(format!(
                    "answers.picks[{ix}].to: this chat has no project folder; send it to \"always\" or a topic, like \"topic:Git\""
                ));
            }
            To::Project => project.push(line),
        }
    }
    // The lines `Preferences/Index` holds already count too; a line it
    // holds already isn't added again.
    let mut keys: Vec<String> = saved.keys.clone();
    let mut new_own = 0;
    let mut new_picks = 0;
    for (ix, line) in always.iter().enumerate() {
        let key = same_key(line);
        if !keys.contains(&key) {
            keys.push(key);
            match ix < own {
                true => new_own += 1,
                false => new_picks += 1,
            }
        }
    }
    let have = saved.keys.len();
    let over = (keys.len() > ALWAYS_MAX) || (saved.more && new_own + new_picks > 0);
    if over {
        let room = ALWAYS_MAX.saturating_sub(have + new_own);
        let fix = "edit_page note=\"Preferences/Index\"";
        return Err(match (have, saved.more, room) {
            (0, false, _) => format!(
                "answers.picks: {} go to always, but Preferences/Index holds {ALWAYS_MAX} lines and setup's own take {own}; send {} of them to a topic, like \"to\": \"topic:Git\"",
                always.len() - own,
                keys.len() - ALWAYS_MAX
            ),
            (_, false, room) if new_picks > room => format!(
                "answers.picks: {new_picks} new lines go to always, but Preferences/Index holds {ALWAYS_MAX} lines, has {have} already, and setup adds {new_own}; send {} of the picks to a topic, like \"to\": \"topic:Git\"",
                new_picks - room
            ),
            _ => format!(
                "answers: Preferences/Index has {} lines already, and setup's own {new_own} don't fit in its {ALWAYS_MAX}; ask the user which of its lines move to a topic note such as Preferences/Git, move them with {fix}, then run setup again",
                match saved.more {
                    true => format!("more than {ALWAYS_MAX}"),
                    false => have.to_string(),
                }
            ),
        });
    }
    notes.push(Note {
        folder: Some(PREFERENCES_FOLDER.into()),
        title: "Index".into(),
        markdown: always.join("\n"),
        add: always,
    });
    for (topic, lines) in topics {
        notes.push(Note {
            folder: Some(PREFERENCES_FOLDER.into()),
            title: topic,
            markdown: lines.join("\n"),
            add: lines,
        });
    }
    if let Some(path) = &plan.project {
        let name = path.rsplit('/').next().unwrap_or(path);
        let about = answers
            .about
            .clone()
            .unwrap_or_else(|| format!("{name}: the code in the {name} repo."));
        let mut markdown = about;
        if !project.is_empty() {
            markdown.push_str("\n\n## Preferences\n");
            markdown.push_str(&project.join("\n"));
        }
        notes.push(Note {
            folder: Some(path.clone()),
            title: "Index".into(),
            markdown,
            add: project,
        });
    }
    notes.push(Note {
        folder: None,
        title: "Index".into(),
        markdown: root_index(answers, plan, today),
        add: vec![],
    });
    Ok(notes)
}

/// The answer line that names the private folder `private`, for a
/// refusal to point at.
fn line_of(plan: &Plan, private: &str) -> &'static str {
    match private {
        AI_FOLDER => "1.1",
        _ if plan.project.as_deref() == Some(private) => "2.1",
        _ => "1.2",
    }
}

/// The first part of `path` that is a folder the scope can't see: setup
/// never shares a private folder, and never makes one beside it.
fn private_part(lib: &AppLibrary, scope: &AiScope, path: &str) -> Option<String> {
    let mut at: Option<FolderId> = None;
    let mut walked: Vec<&str> = vec![];
    for part in path.split('/').filter(|part| !part.trim().is_empty()) {
        walked.push(part.trim());
        let name = part.trim().to_lowercase();
        let found = lib
            .folders()
            .find(|folder| folder.parent() == at && folder.name().to_lowercase() == name)
            .map(|folder| folder.id())?;
        if !lib.ai_folder_shows(found, scope) {
            return Some(walked.join("/"));
        }
        at = Some(found);
    }
    None
}

fn private_refusal(plan: &Plan, private: &str) -> String {
    let name = private.rsplit('/').next().unwrap_or(private);
    let share = format!(
        "You already have a private folder named {name}. You can share it in Flumen (right-click it, Share with AI) and tell me"
    );
    if name.eq_ignore_ascii_case(PREFERENCES_FOLDER) || name.eq_ignore_ascii_case(SKILLS_FOLDER) {
        return format!(
            "answers: nothing was made. Tell the user: \"{share}; Flumen reads {name} by that name, so I can't use another.\" Then call setup again with the same answers"
        );
    }
    let line = line_of(plan, private);
    let other = format!("AI {}", name.to_lowercase());
    let example = match line {
        "1.1" => "{\"1.1\": \"AI apps' notes go beside yours, in the folders below.\"}".to_owned(),
        "2.1" => format!(
            "{{\"2.1\": \"For this repo: {}/{other}.\"}}",
            plan.projects()
        ),
        _ => {
            let swap = |n: &str| match n.eq_ignore_ascii_case(name) {
                true => other.clone(),
                false => n.to_owned(),
            };
            format!(
                "{{\"1.2\": \"Top-level folders: {}, {}, Preferences, Skills, {}.\"}}",
                swap(&plan.projects),
                swap(&plan.topics),
                swap(&plan.archive)
            )
        }
    };
    format!(
        "answers.{line}: nothing was made. Ask the user: \"{share}, or I can use another name, such as {other}. Which do you want?\" Then call setup again with their answer, e.g. answers={example}"
    )
}

async fn make<H: Host>(host: &mut H, call: &Call, raw: &Value) -> Reply {
    let answers = parse_answers(raw)?;
    let here = here(host, call);
    let scope = &call.scope;
    if let Some(last) = host.lib(|lib| {
        lib.ai_folder_index(None, scope)
            .map(|_| root_last_line(lib, scope).unwrap_or_default())
    }) {
        return Err(format!(
            "answers: setup ran before ({last}), and a second run would make a second top-level Index; change its lines with edit_page note=\"Index\" and Preferences with edit_page note=\"Preferences/Index\""
        ));
    }
    let plan = plan(&answers, &here)?;
    let saved = host.lib(|lib| saved_always(lib, scope));
    let notes = notes(&answers, &plan, &here.today, &saved)?;
    // Every folder is checked before anything is made.
    let refused = host.lib(|lib| {
        notes
            .iter()
            .filter_map(|note| note.folder.as_deref())
            .find_map(|folder| {
                private_part(lib, scope, folder).map(|private| private_refusal(&plan, &private))
            })
    });
    if let Some(refused) = refused {
        return Err(refused);
    }
    // The notes already in the AI folder from before setup stay there.
    let in_ai = host.lib(|lib| {
        let Ok(Some(ai)) = lib.ai_resolve_folder(AI_FOLDER, scope) else {
            return 0;
        };
        lib.ai_visible_notes(scope)
            .iter()
            .filter(|note| {
                lib.space_folder(note.id())
                    .is_some_and(|folder| lib.folder_within(folder, ai))
            })
            .count()
    });
    let mut made = vec![];
    let mut kept = vec![];
    let mut added = vec![];
    for note in &notes {
        let path = note.path();
        match put(host, call, note).await? {
            Put::Made => made.push(path),
            Put::Kept => kept.push(path),
            Put::Added(n) => added.push(format!("{path} (+{n})")),
        }
    }
    let mut out = json!({ "made": made });
    if !added.is_empty() {
        out["added_to"] = json!(added);
    }
    if !kept.is_empty() {
        out["kept"] = json!(kept);
    }
    let always = notes
        .iter()
        .find(|note| note.folder.as_deref() == Some(PREFERENCES_FOLDER) && note.title == "Index")
        .map_or(0, |note| note.add.len());
    out["always"] = json!(always);
    if in_ai > 0 {
        out["in_ai"] = json!(in_ai);
    }
    Ok(text(out))
}

enum Put {
    Made,
    Kept,
    /// Lines added to a note that was there.
    Added(usize),
}

/// Makes `note`, or, when a note of its title is already in its folder,
/// adds the lines it doesn't hold yet.
async fn put<H: Host>(host: &mut H, call: &Call, note: &Note) -> Result<Put, String> {
    let scope = &call.scope;
    let now = host.now();
    let field = "answers";
    let (folder, existing) = host.lib_mut(|lib| -> Result<_, String> {
        let folder = match &note.folder {
            Some(path) => lib
                .ai_ensure_folder(path, scope, now)
                .map_err(|err| format!("{field}: {err}"))?,
            None => None,
        };
        Ok((folder, page_in(lib, scope, folder, &note.title)))
    })?;
    let Some(id) = existing else {
        let id = host.lib_mut(|lib| {
            lib.create_ai_page_in(
                Some(&note.title),
                parse_markdown(&note.markdown),
                folder,
                scope,
                &[],
                now,
            )
            .map(|(id, _)| id)
            .map_err(|err| super::create::note_error(err, field))
        })?;
        keep_after(host, call, id);
        return Ok(Put::Made);
    };
    if note.add.is_empty() {
        return Ok(Put::Kept);
    }
    load_visible(host, call, id).await?;
    let missing: Vec<String> = host.lib(|lib| {
        let have: Vec<String> = lib
            .document(id)
            .map(|doc| {
                doc.iter()
                    .map(|(block, _)| same_key(block.text()))
                    .collect()
            })
            .unwrap_or_default();
        note.add
            .iter()
            .filter(|line| !have.contains(&same_key(line)))
            .cloned()
            .collect()
    });
    if missing.is_empty() {
        return Ok(Put::Kept);
    }
    let heading = note.folder != Some(PREFERENCES_FOLDER.into())
        && host.lib(|lib| {
            !lib.document(id).is_some_and(|doc| {
                doc.iter().any(|(block, _)| {
                    matches!(block.kind(), BlockKind::Heading(_))
                        && block.text().trim().eq_ignore_ascii_case("preferences")
                })
            })
        });
    let markdown = match heading {
        true => format!("## Preferences\n{}", missing.join("\n")),
        false => missing.join("\n"),
    };
    keep_before(host, id);
    host.lib_mut(|lib| {
        lib.ai_apply_page_ops(
            id,
            scope,
            None,
            vec![PageOp::AppendMarkdown { markdown }],
            now,
        )
        .map_err(|err| super::create::note_error(err, field))
    })?;
    keep_after(host, call, id);
    Ok(Put::Added(missing.len()))
}

/// The visible page titled `title` directly in `folder`: its `Index` as
/// Flumen finds one, or the oldest of that title.
fn page_in(
    lib: &AppLibrary,
    scope: &AiScope,
    folder: Option<FolderId>,
    title: &str,
) -> Option<SpaceId> {
    if title.eq_ignore_ascii_case(flumen_model::INDEX_TITLE) {
        return lib.ai_folder_index(folder, scope);
    }
    lib.ai_visible_notes(scope)
        .into_iter()
        .filter(|note| {
            note.layout() == Layout::Pages
                && lib.space_folder(note.id()) == folder
                && note
                    .title()
                    .is_some_and(|t| t.as_str().trim().eq_ignore_ascii_case(title))
        })
        .min_by_key(|note| (note.created_at(), note.id()))
        .map(|note| note.id())
}
