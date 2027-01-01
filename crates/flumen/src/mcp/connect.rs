//! Connect inside the running Flumen: the `flumen` command an app runs, what
//! Flumen shares that Connect writes into the apps (the Always preferences,
//! the topic names, and the user's `Skills/`), and the bridge's
//! `instructions` request.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use flumen_model::ALWAYS_MAX;
use flumen_model::export::Cards;
use flumen_model::{
    AiPreference, AiScope, AiTopic, FolderId, INDEX_TITLE, Layout, SKILLS_FOLDER, SpaceId,
};
use flumen_store::Writer;
use gpui::{AsyncApp, Entity};
use serde_json::{Value, json};

use super::publish::{Snapshot, UserSkill};
use super::settings::McpSettings;
use super::shared::{Body, Entry, Place, Shared};
use super::tools::Client;
use crate::loads;
use crate::platform::{short_path, user_path};
use crate::shell::AppLibrary;

/// The most user skills Flumen reads from `Skills/`.
const SKILLS_READ_MAX: usize = 100;
/// The most notes of one skill Flumen reads.
const SKILL_NOTES_MAX: usize = 100;

// ---------------------------------------------------------------------------
// The command
// ---------------------------------------------------------------------------

/// The `flumen` command beside this Flumen: `bin\flumen.exe` once installed,
/// `flumen-cli.exe` beside the app in a dev build. In `Flumen.app` it has a
/// folder of its own, since a Mac takes `flumen` and `Flumen` for one name.
pub fn command_exe(app_exe: &Path) -> Option<PathBuf> {
    let dir = app_exe.parent()?;
    match cfg!(target_os = "macos") {
        true => [
            dir.with_file_name("Helpers").join("flumen"),
            dir.join("flumen-cli"),
        ],
        false => [
            dir.join("bin").join("flumen.exe"),
            dir.join("flumen-cli.exe"),
        ],
    }
    .into_iter()
    .find(|path| path.is_file())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .trim()
            .trim_matches('"')
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// Whether `flumen` typed in a terminal runs `exe`: the first `flumen.exe`
/// on `PATH` (this process's, then the user's) is in `exe`'s folder.
fn runs_as_flumen(exe: &Path, path_dirs: &[PathBuf]) -> bool {
    if exe.file_name().and_then(|n| n.to_str()) != Some("flumen.exe") {
        return false;
    }
    let Some(own) = exe.parent() else {
        return false;
    };
    path_dirs
        .iter()
        .find(|dir| dir.join("flumen.exe").is_file())
        .is_some_and(|dir| same_dir(dir, own))
}

/// A path as a command that works typed in PowerShell, Git Bash, and cmd:
/// forward slashes (Git Bash reads a backslash as an escape), and the
/// short 8.3 form when the path holds a space, as PowerShell would need
/// `& "..."` for a quoted one and Git Bash can't use that. When the volume
/// has no short names, the path is quoted, which Git Bash and cmd run. On a
/// Mac it is one that works in zsh and bash.
pub fn command_text(exe: &Path) -> String {
    if cfg!(target_os = "macos") {
        return super::skill::shell_word(&exe.to_string_lossy());
    }
    let mut text = exe.to_string_lossy().into_owned();
    if text.contains(' ')
        && let Some(short) = short_path(exe)
    {
        text = short;
    }
    let text = text
        .strip_prefix(r"\\?\")
        .unwrap_or(&text)
        .replace('\\', "/");
    match text.contains(' ') {
        true => format!("\"{text}\""),
        false => text,
    }
}

/// The `flumen` command as an app should run it: `flumen` when that runs
/// this Flumen's command from `PATH`, else its full path. `None` when this
/// Flumen has no command beside it. On a Mac always the full path: an app
/// opened from Finder has another `PATH` than a terminal, and one an AI app
/// starts has that app's, so what is on it says nothing of the next start.
pub fn flumen_command() -> Option<String> {
    let app = std::env::current_exe().ok()?;
    let exe = command_exe(&app)?;
    if cfg!(target_os = "macos") {
        return Some(command_text(&exe));
    }
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.extend(user_path());
    Some(match runs_as_flumen(&exe, &dirs) {
        true => "flumen".to_owned(),
        false => command_text(&exe),
    })
}

/// Why no AI app can be given this Flumen's path, if none can: it would run
/// nothing once Flumen is gone from there.
pub fn wont_stay() -> Option<String> {
    #[cfg(target_os = "macos")]
    if !std::env::current_exe().is_ok_and(|exe| crate::platform::stays_put(&exe)) {
        return Some(crate::i18n::tr(super::words::WONT_STAY).to_owned());
    }
    None
}

/// Whether this Flumen is the one the apps were connected from, moved to
/// another folder or replaced by a newer one there: the one they run is
/// gone. While that one is still there this is a second copy, and the person
/// picks between them with **Update**. Only on a Mac, where an app is moved
/// by dragging it. Windows has an installer, which keeps the folder.
#[cfg(target_os = "macos")]
pub fn took_its_place(settings: &McpSettings, home: Option<&Path>, exe: &Path) -> bool {
    let gone = |path: &str| {
        std::fs::symlink_metadata(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    };
    settings.connected_exe.as_deref().is_some_and(gone)
        && super::publish::home_matches(settings, home)
        // A build that isn't packed is somebody's work in progress.
        && exe.parent().is_some_and(|dir| dir.ends_with("Contents/MacOS"))
        && crate::platform::stays_put(exe)
}

// ---------------------------------------------------------------------------
// What Flumen shares
// ---------------------------------------------------------------------------

/// The notes a snapshot reads: `Preferences/Index`, and each skill
/// folder's `Index` and other pages.
struct SkillIds {
    folder: String,
    index: SpaceId,
    notes: Vec<SpaceId>,
}

fn skill_ids(lib: &AppLibrary, scope: &AiScope) -> Vec<SkillIds> {
    let home = lib.ai_home(scope);
    let Some(skills) = lib.ai_home_child(home, SKILLS_FOLDER, scope) else {
        return Vec::new();
    };
    let visible = lib.ai_visible_notes(scope);
    let mut out: Vec<SkillIds> = lib
        .folders()
        .filter(|f| f.parent() == Some(skills) && lib.ai_folder_shows(f.id(), scope))
        .filter_map(|f| {
            let index = lib.ai_folder_index(Some(f.id()), scope)?;
            let mut notes: Vec<(String, SpaceId)> = visible
                .iter()
                .filter(|note| {
                    note.id() != index
                        && note.layout() == Layout::Pages
                        && lib.space_folder(note.id()) == Some(f.id())
                })
                .map(|note| (flumen_model::link_title(note).to_lowercase(), note.id()))
                .collect();
            notes.sort();
            Some(SkillIds {
                folder: f.name().trim().to_owned(),
                index,
                notes: notes
                    .into_iter()
                    .take(SKILL_NOTES_MAX)
                    .map(|(_, id)| id)
                    .collect(),
            })
        })
        .collect();
    out.sort_by_key(|s| s.folder.to_lowercase());
    out.truncate(SKILLS_READ_MAX);
    out
}

/// Loads each of `ids` that isn't in memory yet.
async fn load_all(
    ids: &[SpaceId],
    library: &Entity<AppLibrary>,
    store: &Writer,
    cx: &mut AsyncApp,
) {
    for &id in ids {
        let needs = cx.update(|cx| library.read(cx).needs_document(id));
        if needs {
            let task = cx.update(|cx| loads::load(store, library, id, cx));
            let _ = task.await;
        }
    }
}

/// The projects whose `Index` notes Connect copies, as `context`
/// and the instructions give them: every folder that can be an
/// app's project, by the one rule Settings offers them with
/// (`Library::ai_project_folders`), by its path, with its `Index`. Never
/// cut: an Index left out would change with no word to the user. The
/// instructions carry only
/// the caller's own project's.
fn project_indexes(lib: &AppLibrary, scope: &AiScope) -> Vec<(FolderId, String, SpaceId)> {
    // The AI folder's `Index` is the layout, as the top-level one was: no
    // project's.
    let home = lib.ai_home(scope).folder();
    lib.ai_project_folders(scope)
        .into_iter()
        .filter(|f| Some(*f) != home)
        .filter_map(|f| {
            let index = lib.ai_folder_index(Some(f), scope)?;
            Some((f, lib.folder_path(f), index))
        })
        .collect()
}

/// The notes [`shared`] reads with the AI tag `tag`.
pub fn shared_ids(lib: &AppLibrary, tag: &str) -> Vec<SpaceId> {
    let scope = AiScope::new(tag.to_owned());
    let mut ids = lib.ai_context_notes(&scope);
    for skill in skill_ids(lib, &scope) {
        ids.push(skill.index);
        ids.extend(skill.notes);
    }
    ids.extend(
        project_indexes(lib, &scope)
            .into_iter()
            .map(|(_, _, id)| id),
    );
    ids
}

/// Loads every note Connect copies, with the AI tag `tag`, so
/// [`shared`] knows what each holds. The library never lets a document
/// go, so after the first time this only checks.
pub async fn load_shared(
    library: &Entity<AppLibrary>,
    store: &Writer,
    tag: &str,
    cx: &mut AsyncApp,
) {
    let ids = cx.update(|cx| shared_ids(library.read(cx), tag));
    load_all(&ids, library, store, cx).await;
}

/// A page's text as Connect copies it, a link to a note AI apps don't see
/// showing neither link nor title.
fn page_markdown(lib: &AppLibrary, id: SpaceId, scope: &AiScope) -> Option<String> {
    let doc = lib.document(id)?;
    if doc.layout() != Layout::Pages {
        return None;
    }
    let hidden = |note| lib.ai_hidden_title(note, scope);
    let (markdown, _) =
        flumen_model::markdown_hiding(doc, "note", &hidden, |_| None::<&str>, Cards::Shorthand);
    Some(markdown.trim_end().to_owned())
}

/// A page's own text as Markdown, every link as it is, each naming its
/// note's title: part of what tells two copies of a shared note apart, so a
/// change to a link AI apps can't see counts too.
fn own_markdown(lib: &AppLibrary, id: SpaceId) -> Option<String> {
    let doc = lib.document(id)?;
    if doc.layout() != Layout::Pages {
        return None;
    }
    let titles = |note| lib.space(note).map(flumen_model::link_title);
    let (markdown, _) = flumen_model::vault_markdown(doc, "files", &titles, |_| None::<&str>);
    Some(markdown.trim_end().to_owned())
}

/// What Connect copies now, of the notes AI apps see with no project
/// (so nothing private): `Preferences/Index`, the Preferences topics, each
/// skill's pages, and each project's `Index`, each whole. The layout's
/// `Index`, in the AI folder or at the top level, is no instruction the
/// apps get. A note whose document isn't in
/// memory is there as not loaded, so a note that comes in before it is
/// loaded still counts.
pub fn shared(lib: &AppLibrary, tag: &str) -> Shared {
    let scope = AiScope::new(tag.to_owned());
    let home = lib.ai_home_path(lib.ai_home(&scope));
    let mut out = Shared::new();
    for pref in lib.ai_preferences(tag) {
        let body = match (lib.document(pref.id), lib.ai_page_lines(pref.id, tag)) {
            (Some(_), Some(lines)) => Body::Lines {
                markdown: page_markdown(lib, pref.id, &scope).unwrap_or_else(|| lines.join("\n")),
                lines,
            },
            _ => Body::NotLoaded,
        };
        out.insert(
            pref.id,
            Entry {
                place: match pref.index {
                    true => Place::Always,
                    false => Place::Topic,
                },
                title: pref.topic.title.trim().to_owned(),
                body,
                own: own_markdown(lib, pref.id),
                home: home.clone(),
            },
        );
    }
    for skill in skill_ids(lib, &scope) {
        let pages = std::iter::once((skill.index, Place::SkillIndex(skill.folder.clone()))).chain(
            skill
                .notes
                .iter()
                .map(|id| (*id, Place::SkillNote(skill.folder.clone()))),
        );
        for (id, place) in pages {
            let Some(note) = lib.space(id) else {
                continue;
            };
            let body = match lib.document(id) {
                Some(_) => page_markdown(lib, id, &scope).map_or(Body::Unknown, Body::Markdown),
                None => Body::NotLoaded,
            };
            out.insert(
                id,
                Entry {
                    place,
                    title: flumen_model::link_title(note).trim().to_owned(),
                    body,
                    own: own_markdown(lib, id),
                    home: home.clone(),
                },
            );
        }
    }
    for (_, path, id) in project_indexes(lib, &scope) {
        let Some(note) = lib.space(id) else {
            continue;
        };
        let body = match lib.document(id) {
            Some(_) => index_markdown(lib, id, &scope).map_or(Body::Unknown, Body::Markdown),
            None => Body::NotLoaded,
        };
        out.entry(id).or_insert(Entry {
            place: Place::ProjectIndex(path),
            title: flumen_model::link_title(note).trim().to_owned(),
            body,
            own: own_markdown(lib, id),
            home: home.clone(),
        });
    }
    out
}

/// The home Index controls routing and templates without being published
/// by Connect. Include its visible text when judging and undoing AI edits.
pub(super) fn guarded(lib: &AppLibrary, tag: &str) -> Shared {
    let mut notes = shared(lib, tag);
    let scope = AiScope::new(tag.to_owned());
    let home = lib.ai_home(&scope);
    if let Some(id) = lib.ai_home_index(home, &scope) {
        notes.entry(id).or_insert_with(|| Entry {
            place: Place::Layout,
            home: lib.ai_home_path(home),
            title: flumen_model::INDEX_TITLE.to_owned(),
            body: page_markdown(lib, id, &scope).map_or(Body::NotLoaded, Body::Markdown),
            own: own_markdown(lib, id),
        });
    }
    notes
}

/// An `Index` page's text as `context` and the instructions give a
/// project's, whole, a link to a note AI apps don't see showing neither
/// link nor title.
fn index_markdown(lib: &AppLibrary, id: SpaceId, scope: &AiScope) -> Option<String> {
    let doc = lib.document(id)?;
    if doc.layout() != Layout::Pages {
        return None;
    }
    let hidden = |note| lib.ai_hidden_title(note, scope);
    let (markdown, _) = flumen_model::markdown_hiding(
        doc,
        INDEX_TITLE,
        &hidden,
        |_| None::<&str>,
        Cards::Shorthand,
    );
    Some(markdown.trim_end().to_owned())
}

/// The Preferences of `copied`, for `Library::ai_context_with`.
pub fn preferences_of(copied: &[(SpaceId, Entry)]) -> Vec<AiPreference> {
    copied
        .iter()
        .filter_map(|(id, entry)| {
            let index = match entry.place {
                Place::Always => true,
                Place::Topic => false,
                _ => return None,
            };
            let Body::Lines { lines, .. } = &entry.body else {
                return None;
            };
            Some(AiPreference {
                id: *id,
                index,
                topic: AiTopic {
                    title: entry.title.clone(),
                    lines: lines.iter().take(ALWAYS_MAX).cloned().collect(),
                    truncated: lines.len() > ALWAYS_MAX,
                },
            })
        })
        .collect()
}

/// The user skills of `copied`: each skill folder with an `Index`, by
/// name, its other pages by title. Where two entries give the same place
/// the first wins.
fn skills_of(copied: &[(SpaceId, Entry)]) -> Vec<UserSkill> {
    let mut indexes: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut notes: BTreeMap<String, BTreeMap<String, (String, String)>> = BTreeMap::new();
    for (_, entry) in copied {
        let Body::Markdown(markdown) = &entry.body else {
            continue;
        };
        match &entry.place {
            Place::SkillIndex(folder) => {
                indexes
                    .entry(folder.to_lowercase())
                    .or_insert_with(|| (folder.clone(), markdown.clone()));
            }
            Place::SkillNote(folder) => {
                notes
                    .entry(folder.to_lowercase())
                    .or_default()
                    .entry(entry.title.to_lowercase())
                    .or_insert_with(|| (entry.title.clone(), markdown.clone()));
            }
            _ => {}
        }
    }
    indexes
        .into_iter()
        .take(SKILLS_READ_MAX)
        .map(|(key, (folder, index))| UserSkill {
            folder,
            index,
            notes: notes
                .remove(&key)
                .unwrap_or_default()
                .into_values()
                .take(SKILL_NOTES_MAX)
                .collect(),
        })
        .collect()
}

/// What Connect writes into the apps now, with the AI tag `tag`. Load the
/// shared notes first ([`load_shared`]).
pub fn snapshot(lib: &AppLibrary, tag: &str) -> Snapshot {
    let copied: Vec<(SpaceId, Entry)> = shared(lib, tag).into_iter().collect();
    snapshot_of(lib, tag, &copied)
}

/// What Connect writes into the apps, from what it copies (`copied`).
fn snapshot_of(lib: &AppLibrary, tag: &str, copied: &[(SpaceId, Entry)]) -> Snapshot {
    let scope = AiScope::new(tag.to_owned());
    let context = lib.ai_context_with(&scope, &preferences_of(copied));
    Snapshot {
        always: super::tools::workspace::instructions(lib, &scope, context.always),
        always_truncated: context.always_truncated,
        topics: context.topic_lines,
        skills: skills_of(copied),
        setup_done: context.setup_done,
        home: context.home,
    }
}

// ---------------------------------------------------------------------------
// The bridge's `instructions`
// ---------------------------------------------------------------------------

/// Answers the bridge's `instructions` request once the notes it reads are
/// loaded: what its instructions carry of the user, for the app the
/// request's `client` names.
pub fn instructions_result(lib: &AppLibrary, req: &Value, settings: &McpSettings) -> Value {
    if !settings.enabled {
        return json!({ "ok": false, "error": "AI apps are off in Flumen. Turn them on in Flumen: Settings, AI apps." });
    }
    if !settings.notes_access.can_read() {
        return json!({ "ok": true, "result": { "setup_done": true, "notes": "off" } });
    }
    let client = Client::from_request(req.get("client"));
    let context = lib.ai_context(&client.scope(lib, settings));
    json!({ "ok": true, "result": {
        "setup_done": context.setup_done,
        "home": context.home,
        "always": super::tools::workspace::instructions(lib,&client.scope(lib,settings),context.always),
        "always_truncated": context.always_truncated,
        "topics": context.topics,
        "topic_lines": context.topic_lines.iter().map(|topic| json!({
            "title": topic.title,
            "lines": topic.lines,
            "truncated": topic.truncated,
        })).collect::<Vec<_>>(),
        "project": context.project,
        "project_index": context.project_index,
        "can_write": settings.notes_access.can_write(),
    }})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn a_moved_or_replaced_app_takes_over_and_a_second_copy_does_not() {
        let root =
            std::env::temp_dir().join(format!("flumen-took-its-place-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let program = |app: &str| {
            let program = root.join(app).join("Contents/MacOS/Flumen");
            std::fs::create_dir_all(program.parent().unwrap()).unwrap();
            std::fs::write(&program, "").unwrap();
            program
        };
        let old = program("Downloads/Flumen.app");
        let here = program("Applications/Flumen.app");
        let home = root.join("home");
        let mut settings = McpSettings {
            connected_exe: Some(old.to_string_lossy().into_owned()),
            connected_home: Some(home.to_string_lossy().into_owned()),
            ..McpSettings::default()
        };
        let takes = |settings: &McpSettings, exe: &Path| took_its_place(settings, Some(&home), exe);

        assert!(!takes(&settings, &here), "the one they run is still there");
        std::fs::remove_dir_all(root.join("Downloads")).unwrap();
        assert!(takes(&settings, &here));
        // Nothing of this Mac's was set up under another home folder, as in a
        // data folder that came from Windows.
        assert!(!took_its_place(&settings, Some(&root), &here));
        let loose = root.join("target/debug/flumen");
        std::fs::create_dir_all(loose.parent().unwrap()).unwrap();
        std::fs::write(&loose, "").unwrap();
        assert!(!takes(&settings, &loose), "a build that isn't packed");
        assert!(!takes(&settings, &old), "this one is gone too");
        settings.connected_exe = None;
        assert!(!takes(&settings, &here), "no app was ever connected");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_command_is_found_in_the_app_and_beside_a_build() {
        let root = std::env::temp_dir().join(format!("flumen command {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app = root.join("Flumen.app/Contents/MacOS/Flumen");
        assert_eq!(command_exe(&app), None);
        for (app, command) in [
            (app, root.join("Flumen.app/Contents/Helpers/flumen")),
            (
                root.join("debug/flumen"),
                root.join("debug").join("flumen-cli"),
            ),
        ] {
            std::fs::create_dir_all(command.parent().unwrap()).unwrap();
            std::fs::write(&command, "").unwrap();
            assert_eq!(command_exe(&app).as_ref(), Some(&command));
            assert_eq!(command_text(&command), format!("\"{}\"", command.display()));
        }
        assert_eq!(
            command_text(Path::new(
                "/Applications/Flumen.app/Contents/Helpers/flumen"
            )),
            "/Applications/Flumen.app/Contents/Helpers/flumen"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_command_path_runs_in_powershell_git_bash_and_cmd() {
        let root = std::env::temp_dir().join(format!(
            "flumen connect {}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let exe = root.join("bin").join("flumen.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "").unwrap();
        let text = command_text(&exe);
        assert!(!text.contains('\\'), "{text}");
        assert!(
            !text.contains(' ') || (text.starts_with('"') && text.ends_with('"')),
            "{text}"
        );
        if !text.starts_with('"') {
            // The short form names the same file.
            assert!(Path::new(&text).is_file(), "{text}");
        }
        let plain = PathBuf::from(r"C:\Flumen\bin\flumen.exe");
        assert_eq!(command_text(&plain), "C:/Flumen/bin/flumen.exe");

        assert_eq!(command_exe(&root.join("flumen.exe")), Some(exe.clone()));
        assert!(runs_as_flumen(&exe, &[root.join("bin")]));
        let other = root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("flumen.exe"), "").unwrap();
        assert!(
            !runs_as_flumen(&exe, &[other.clone(), root.join("bin")]),
            "another flumen.exe comes first"
        );
        assert!(!runs_as_flumen(
            &root.join("flumen-cli.exe"),
            std::slice::from_ref(&root)
        ));
        let _ = std::fs::remove_dir_all(&root);
    }
}
