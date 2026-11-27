//! What the companion's bar remembers between launches, in
//! `companion.json` beside the database: the note cards were last sent
//! to, and whether the hint line has done its job. They are preferences,
//! not note content, so a lost file costs only them.

use std::path::PathBuf;

use flumen_model::SpaceId;
use gpui::{App, Global};
use serde_json::{Value, json};

#[derive(Default)]
pub struct BarPrefs {
    /// The note the last cards went to.
    pub cards_to: Option<SpaceId>,
    /// Set by the first capture, after which the hint line stays away.
    pub hints_seen: bool,
    path: Option<PathBuf>,
}

impl Global for BarPrefs {}

fn hex(id: SpaceId) -> String {
    id.to_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<SpaceId> {
    if text.len() != 32 || !text.is_ascii() {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..16)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok())
        .collect();
    SpaceId::from_bytes(&bytes?)
}

fn parse(value: &Value) -> BarPrefs {
    BarPrefs {
        cards_to: value
            .get("cards_to")
            .and_then(Value::as_str)
            .and_then(from_hex),
        hints_seen: value
            .get("hints_seen")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        path: None,
    }
}

/// Reads the saved preferences from `path`, or the first-run ones.
pub fn load(path: PathBuf, cx: &mut App) {
    let saved = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let prefs = BarPrefs {
        path: Some(path),
        ..saved.as_ref().map(parse).unwrap_or_default()
    };
    cx.set_global(prefs);
}

pub fn cards_to(cx: &App) -> Option<SpaceId> {
    cx.try_global::<BarPrefs>().and_then(|prefs| prefs.cards_to)
}

pub fn hints_seen(cx: &App) -> bool {
    cx.try_global::<BarPrefs>()
        .is_some_and(|prefs| prefs.hints_seen)
}

/// Changes the preferences and writes them, when they were loaded.
pub fn update(cx: &mut App, change: impl FnOnce(&mut BarPrefs)) {
    if !cx.has_global::<BarPrefs>() {
        cx.set_global(BarPrefs::default());
    }
    let prefs = cx.global_mut::<BarPrefs>();
    let (before_to, before_seen) = (prefs.cards_to, prefs.hints_seen);
    change(prefs);
    if (prefs.cards_to, prefs.hints_seen) == (before_to, before_seen) {
        return;
    }
    if let Some(path) = &prefs.path {
        // A failed save costs the preference and nothing else.
        let _ = save(path, prefs);
    }
}

/// Writes `prefs` to `path` through a temporary file swapped in, so a
/// crash mid-write leaves the old file whole.
fn save(path: &std::path::Path, prefs: &BarPrefs) -> std::io::Result<()> {
    let text = json!({
        "cards_to": prefs.cards_to.map(hex),
        "hints_seen": prefs.hints_seen,
    })
    .to_string();
    crate::pdf::view::annotate::write_swapped(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_id_survives_the_file_and_junk_is_ignored() {
        let id = SpaceId::from_bytes(&[0xab; 16]).unwrap();
        let value: Value =
            serde_json::from_str(&json!({"cards_to": hex(id), "hints_seen": true}).to_string())
                .unwrap();
        let prefs = parse(&value);
        assert_eq!(prefs.cards_to, Some(id));
        assert!(prefs.hints_seen);
        let junk = parse(&json!({"cards_to": "zz", "hints_seen": "yes"}));
        assert_eq!((junk.cards_to, junk.hints_seen), (None, false));
        assert_eq!(from_hex("ab"), None);
    }

    #[test]
    fn the_file_is_swapped_in_whole_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("flumen-bar-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("companion.json");
        std::fs::write(&path, b"{\"cards_to\": null, \"hints_seen\": false}").unwrap();
        let id = SpaceId::from_bytes(&[0x5a; 16]).unwrap();
        let prefs = BarPrefs {
            cards_to: Some(id),
            hints_seen: true,
            path: None,
        };
        save(&path, &prefs).unwrap();
        let back = parse(&serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap());
        assert_eq!((back.cards_to, back.hints_seen), (Some(id), true));
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            left,
            vec![std::ffi::OsString::from("companion.json")],
            "no temporary file is left"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
