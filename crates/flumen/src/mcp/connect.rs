//! Connect inside the running Flumen: the `flumen` command an app runs, what
//! Flumen shares that Connect writes into the apps (the Always preferences,
//! the topic names, and the user's `Skills/`), and the bridge's
//! `instructions` request.

use std::path::{Path, PathBuf};

use flumen_model::export::{Cards, markdown_with};
use flumen_model::{AiScope, Layout, SKILLS_FOLDER, SpaceId};
use flumen_store::Writer;
use gpui::{AsyncApp, Entity};
use serde_json::{Value, json};

use super::publish::{Snapshot, UserSkill};
use super::settings::McpSettings;
use super::tools::Client;
use crate::loads;
use crate::shell::AppLibrary;

/// The most user skills Flumen reads from `Skills/`.
const SKILLS_READ_MAX: usize = 100;
/// The most notes of one skill Flumen reads.
const SKILL_NOTES_MAX: usize = 100;

// ---------------------------------------------------------------------------
// The command
// ---------------------------------------------------------------------------

/// The `flumen` command beside this Flumen: `bin\flumen.exe` once installed,
/// `flumen-cli.exe` beside the app in a dev build.
pub fn command_exe(app_exe: &Path) -> Option<PathBuf> {
    let dir = app_exe.parent()?;
    [
        dir.join("bin").join("flumen.exe"),
        dir.join("flumen-cli.exe"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

/// `%VAR%` in a `PATH` entry, expanded from this process's environment.
fn expand(entry: &str) -> String {
    let mut out = String::new();
    let mut rest = entry;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => {
                let name = &after[..end];
                match std::env::var(name) {
                    Ok(value) if !name.is_empty() => out.push_str(&value),
                    _ => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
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

/// The user's own `PATH`, as Windows keeps it for new terminals.
fn user_path() -> Vec<PathBuf> {
    let Ok(key) = windows_registry::CURRENT_USER.open("Environment") else {
        return Vec::new();
    };
    let Ok(raw) = key.get_string("Path") else {
        return Vec::new();
    };
    raw.split(';')
        .filter(|entry| !entry.trim().is_empty())
        .map(|entry| PathBuf::from(expand(entry.trim())))
        .collect()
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
/// has no short names, the path is quoted, which Git Bash and cmd run.
pub fn command_text(exe: &Path) -> String {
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

fn short_path(path: &Path) -> Option<String> {
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    use windows::core::HSTRING;
    let wide = HSTRING::from(path.as_os_str());
    let mut buf = vec![0u16; 1024];
    // SAFETY: `wide` is NUL-terminated and `buf` is a writable buffer of
    // its stated length.
    let len = unsafe { GetShortPathNameW(&wide, Some(&mut buf)) } as usize;
    (len > 0 && len < buf.len()).then(|| String::from_utf16_lossy(&buf[..len]))
}

/// The `flumen` command as an app should run it: `flumen` when that runs
/// this Flumen's command from `PATH`, else its full path. `None` when this
/// Flumen has no command beside it.
pub fn flumen_command() -> Option<String> {
    let app = std::env::current_exe().ok()?;
    let exe = command_exe(&app)?;
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.extend(user_path());
    Some(match runs_as_flumen(&exe, &dirs) {
        true => "flumen".to_owned(),
        false => command_text(&exe),
    })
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
    let Some(skills) = lib
        .folders()
        .find(|f| {
            f.parent().is_none()
                && f.name().trim().eq_ignore_ascii_case(SKILLS_FOLDER)
                && lib.ai_folder_shows(f.id(), scope)
        })
        .map(|f| f.id())
    else {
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

fn page_markdown(lib: &AppLibrary, id: SpaceId) -> Option<String> {
    let doc = lib.document(id)?;
    if doc.layout() != Layout::Pages {
        return None;
    }
    let (markdown, _) = markdown_with(doc, "note", vec![], |_| None::<&str>, Cards::Shorthand);
    Some(markdown.trim_end().to_owned())
}

/// What Flumen shares that Connect writes into the apps: only notes AI
/// apps see, with no project, so nothing private.
pub async fn gather_snapshot(
    library: Entity<AppLibrary>,
    store: Writer,
    tag: String,
    cx: &mut AsyncApp,
) -> Snapshot {
    let scope = AiScope::new(tag);
    let (context_ids, skills) = cx.update(|cx| {
        let lib = library.read(cx);
        (lib.ai_context_notes(&scope), skill_ids(lib, &scope))
    });
    let mut ids = context_ids;
    for skill in &skills {
        ids.push(skill.index);
        ids.extend(&skill.notes);
    }
    load_all(&ids, &library, &store, cx).await;
    cx.update(|cx| {
        let lib = library.read(cx);
        let context = lib.ai_context(&scope);
        let skills = skills
            .iter()
            .filter(|s| lib.ai_visible(s.index, &scope))
            .filter_map(|s| {
                Some(UserSkill {
                    folder: s.folder.clone(),
                    index: page_markdown(lib, s.index)?,
                    notes: s
                        .notes
                        .iter()
                        .filter(|id| lib.ai_visible(**id, &scope))
                        .filter_map(|id| {
                            let title = flumen_model::link_title(lib.space(*id)?);
                            Some((title.trim().to_owned(), page_markdown(lib, *id)?))
                        })
                        .collect(),
                })
            })
            .collect();
        Snapshot {
            always: context.always,
            always_truncated: context.always_truncated,
            topics: context.topic_lines,
            skills,
            setup_done: context.setup_done,
        }
    })
}

// ---------------------------------------------------------------------------
// The bridge's `instructions`
// ---------------------------------------------------------------------------

/// Answers the bridge's `instructions` request: what its instructions
/// carry of the user, for the app the request's `client` names.
pub async fn instructions_reply(
    req: &Value,
    library: Entity<AppLibrary>,
    store: Writer,
    settings: &McpSettings,
    cx: &mut AsyncApp,
) -> Value {
    if !settings.enabled {
        return json!({ "ok": false, "error": "Local AI (MCP) is disabled in Flumen Settings." });
    }
    if !settings.notes_access.can_read() {
        return json!({ "ok": true, "result": { "setup_done": true, "notes": "off" } });
    }
    // The same scope a tool call from this app gets.
    let client = Client::from_request(req.get("client"));
    let (scope, ids) = cx.update(|cx| {
        let lib = library.read(cx);
        let scope = client.scope(lib, settings);
        let ids = lib.ai_context_notes(&scope);
        (scope, ids)
    });
    load_all(&ids, &library, &store, cx).await;
    let context = cx.update(|cx| library.read(cx).ai_context(&scope));
    json!({ "ok": true, "result": {
        "setup_done": context.setup_done,
        "always": context.always,
        "always_truncated": context.always_truncated,
        "topics": context.topics,
        "topic_lines": context.topic_lines.iter().map(|topic| json!({
            "title": topic.title,
            "lines": topic.lines,
            "truncated": topic.truncated,
        })).collect::<Vec<_>>(),
        "project": context.project,
        "project_index": context.project_index,
        "strict": context.strict,
        "can_write": settings.notes_access.can_write(),
    }})
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn path_entries_expand_their_variables() {
        // SAFETY: tests in this module don't read this variable elsewhere.
        unsafe { std::env::set_var("FLUMEN_CONNECT_TEST_DIR", r"C:\Users\me") };
        assert_eq!(
            expand(r"%FLUMEN_CONNECT_TEST_DIR%\AppData\bin"),
            r"C:\Users\me\AppData\bin"
        );
        assert_eq!(expand("%NOT_SET_ANYWHERE_X%\\x"), "%NOT_SET_ANYWHERE_X%\\x");
        assert_eq!(expand("100%"), "100%");
    }
}
