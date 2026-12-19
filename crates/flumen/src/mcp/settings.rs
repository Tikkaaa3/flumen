//! Persisted settings for AI apps, the opt-in bridge to Flumen.
//!
//! Stored in `<data_dir>/mcp.json` (atomic write) so the `flumen.exe --mcp`
//! stdio bridge can check whether MCP is enabled before deciding whether to
//! launch Flumen silently in the tray, without touching the `EXCLUSIVE` SQLite
//! database.

use crate::i18n::tr;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use flumen_model::{DEFAULT_AI_TAG, parse_allowlist_tag};
use serde_json::{Value, json};

pub const SETTINGS_FILE: &str = "mcp.json";

/// When an AI app's change to Preferences, Skills, or a project's Index
/// waits for the user's yes in the app's chat. Every change is told
/// either way, with Undo.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AskLevel {
    /// Never: each change lands and is told.
    Tell,
    /// Changes to persistent instructions, including appends and imports.
    #[default]
    Crucial,
    /// Every change.
    Every,
}

impl AskLevel {
    pub const ALL: [AskLevel; 3] = [AskLevel::Tell, AskLevel::Crucial, AskLevel::Every];

    pub fn label(self) -> &'static str {
        match self {
            AskLevel::Tell => tr("Tell me"),
            AskLevel::Crucial => tr("Ask for big changes"),
            AskLevel::Every => tr("Always ask"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            AskLevel::Tell => "tell",
            AskLevel::Crucial => "crucial",
            AskLevel::Every => "every",
        }
    }

    pub fn from_key(key: &str) -> Option<AskLevel> {
        AskLevel::ALL.into_iter().find(|level| level.key() == key)
    }
}

/// Level of access granted to `#<allowlist_tag>` notes. Permanent delete is
/// never offered at any level.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum NotesAccess {
    Off,
    #[default]
    ReadOnly,
    ReadWrite,
}

impl NotesAccess {
    pub const ALL: [NotesAccess; 3] = [
        NotesAccess::Off,
        NotesAccess::ReadOnly,
        NotesAccess::ReadWrite,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NotesAccess::Off => tr("Off"),
            NotesAccess::ReadOnly => tr("Read"),
            NotesAccess::ReadWrite => tr("Read and write"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            NotesAccess::Off => "off",
            NotesAccess::ReadOnly => "read_only",
            NotesAccess::ReadWrite => "read_write",
        }
    }

    pub fn from_key(key: &str) -> Option<NotesAccess> {
        NotesAccess::ALL.into_iter().find(|v| v.key() == key)
    }

    pub fn can_read(self) -> bool {
        matches!(self, NotesAccess::ReadOnly | NotesAccess::ReadWrite)
    }

    pub fn can_write(self) -> bool {
        matches!(self, NotesAccess::ReadWrite)
    }
}

/// How an AI app reaches Flumen: the `flumen` command, for apps with a
/// terminal, or the MCP tools, for chat apps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WayIn {
    Command,
    Mcp,
}

impl WayIn {
    pub fn key(self) -> &'static str {
        match self {
            WayIn::Command => "command",
            WayIn::Mcp => "mcp",
        }
    }

    pub fn from_key(key: &str) -> Option<WayIn> {
        [WayIn::Command, WayIn::Mcp]
            .into_iter()
            .find(|way| way.key() == key)
    }
}

/// The keys of the apps a connection can be for, as `mcp.json` names them.
pub const APP_KEYS: [&str; 12] = [
    "claude",
    "claude-desktop",
    "codex",
    "antigravity",
    "opencode",
    "pi",
    "cursor",
    "windsurf",
    "gemini-cli",
    "copilot",
    "terminal",
    "unknown",
];

/// One AI app's connection, as Settings sets it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ConnectionSettings {
    /// `None`: the app's default way in.
    pub way: Option<WayIn>,
}

impl ConnectionSettings {
    /// A connection from its `mcp.json` value; a field that is missing or
    /// of the wrong kind takes its default. Fields older versions wrote
    /// (`project`, `strict`, `asks`) are read past and not written back.
    fn from_json(value: &Value) -> ConnectionSettings {
        ConnectionSettings {
            way: value
                .get("way")
                .and_then(Value::as_str)
                .and_then(WayIn::from_key),
        }
    }

    fn to_json(&self) -> Value {
        json!({ "way": self.way.map(WayIn::key) })
    }
}

/// Opt-in settings for AI apps. Off by default.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct McpSettings {
    /// Master switch. Off by default; zero background threads when false.
    pub enabled: bool,
    /// Access level for notes carrying `allowlist_tag`.
    pub notes_access: NotesAccess,
    /// Allow MCP tools to read, create, and update Tasks.
    pub allow_tasks: bool,
    /// Allow MCP tools to read and control the Focus timer.
    pub allow_timer: bool,
    /// Allow `trash_note` to move allowlisted notes to the Trash. It takes
    /// effect only with `NotesAccess::ReadWrite`; see `can_trash`.
    pub allow_trash: bool,
    /// Tag name (without leading `#`) that opts a note into AI access.
    pub allowlist_tag: String,
    /// When an AI app's change to the notes Connect copies asks first.
    pub ask_level: AskLevel,
    /// Each AI app's connection, by its key in [`APP_KEYS`].
    pub connections: BTreeMap<String, ConnectionSettings>,
    /// The apps Connect set up, by key, and the way in it wrote for each.
    /// Connect keeps their files current and removes exactly these on
    /// disconnect.
    pub connected: BTreeMap<String, WayIn>,
    /// The home folder Connect set those apps up in. Flumen writes into the
    /// apps only under this folder, so a data folder copied to another
    /// user, or one whose `mcp.json` was written by hand, writes nothing.
    pub connected_home: Option<String>,
    /// The one pass that tags every note already in a shared folder ran
    /// (M31c), so it never runs again.
    pub shared_notes_tagged: bool,
    /// The Flumen program Connect set the apps up from. Another Flumen on
    /// the same data folder (a dev build beside the installed one) leaves
    /// their files alone until the user connects or updates them there.
    pub connected_exe: Option<String>,
    /// Connections whose value isn't an object, kept as they were so a
    /// save doesn't drop them from the file. They give no scope.
    pub unparsed_connections: BTreeMap<String, Value>,
    /// Keys of `mcp.json` this Flumen doesn't know, kept as they were for
    /// the newer Flumen that wrote them.
    pub extra: serde_json::Map<String, Value>,
}

/// The keys of `mcp.json` this Flumen reads; the rest go to `extra`, but
/// for [`RETIRED_KEYS`].
const KNOWN_KEYS: [&str; 13] = [
    "enabled",
    "ask_level",
    "notes_access",
    "allow_tasks",
    "allow_timer",
    "allow_trash",
    "allowlist_tag",
    "connections",
    "connected",
    "connected_home",
    "shared_notes_tagged",
    "connected_exe",
    "unparsed_connections",
];

/// Keys older versions wrote that this Flumen reads past and drops: the
/// connection codes and the apps taken as connected from before M31.
const RETIRED_KEYS: [&str; 2] = ["codes", "adopted"];

impl Default for McpSettings {
    fn default() -> McpSettings {
        McpSettings {
            enabled: false,
            notes_access: NotesAccess::ReadOnly,
            allow_tasks: false,
            allow_timer: false,
            allow_trash: false,
            allowlist_tag: DEFAULT_AI_TAG.to_owned(),
            ask_level: AskLevel::default(),
            connections: BTreeMap::new(),
            connected: BTreeMap::new(),
            connected_home: None,
            shared_notes_tagged: false,
            connected_exe: None,
            unparsed_connections: BTreeMap::new(),
            extra: serde_json::Map::new(),
        }
    }
}

impl McpSettings {
    /// True when AI apps may move allowlisted notes to the Trash: the
    /// switch is on and notes can be edited.
    pub fn can_trash(&self) -> bool {
        self.allow_trash && self.notes_access.can_write()
    }

    pub fn file_path(data_dir: &Path) -> PathBuf {
        data_dir.join(SETTINGS_FILE)
    }

    /// Loads `mcp.json` from `data_dir`, returning safe defaults (disabled) if
    /// missing or malformed.
    pub fn load(data_dir: &Path) -> McpSettings {
        let Ok(bytes) = std::fs::read(Self::file_path(data_dir)) else {
            return McpSettings::default();
        };
        Self::from_json_bytes(&bytes)
    }

    /// Whether `mcp.json` in `data_dir` is missing or holds a JSON object,
    /// so that saving what [`McpSettings::load`] gave loses nothing: a
    /// file that couldn't be read or parsed loads as the defaults, and
    /// saving those would overwrite the user's settings.
    pub fn safe_to_save_loaded(data_dir: &Path) -> bool {
        match std::fs::read(Self::file_path(data_dir)) {
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes).is_ok_and(|v| v.is_object()),
            Err(err) => err.kind() == std::io::ErrorKind::NotFound,
        }
    }

    pub fn from_json_bytes(bytes: &[u8]) -> McpSettings {
        let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
            return McpSettings::default();
        };
        let enabled = value
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let notes_access = value
            .get("notes_access")
            .and_then(Value::as_str)
            .and_then(NotesAccess::from_key)
            .unwrap_or_default();
        let allow_tasks = value
            .get("allow_tasks")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let allow_timer = value
            .get("allow_timer")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let allow_trash = value
            .get("allow_trash")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let allowlist_tag = value
            .get("allowlist_tag")
            .and_then(Value::as_str)
            .and_then(parse_allowlist_tag)
            .map(|t| t.as_str().to_owned())
            .unwrap_or_else(|| DEFAULT_AI_TAG.to_owned());
        let connections = value
            .get("connections")
            .and_then(Value::as_object)
            .map(|apps| {
                apps.iter()
                    .filter(|(key, value)| !key.trim().is_empty() && value.is_object())
                    .map(|(key, value)| (key.clone(), ConnectionSettings::from_json(value)))
                    .collect()
            })
            .unwrap_or_default();
        // A connection that isn't an object is kept as it is, so saving
        // doesn't drop it; it gives no scope.
        let mut unparsed_connections: BTreeMap<String, Value> = value
            .get("unparsed_connections")
            .and_then(Value::as_object)
            .map(|apps| apps.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        if let Some(apps) = value.get("connections").and_then(Value::as_object) {
            for (key, raw) in apps {
                if !key.trim().is_empty() && !raw.is_object() {
                    unparsed_connections.insert(key.clone(), raw.clone());
                }
            }
        }
        let extra = value
            .as_object()
            .map(|all| {
                all.iter()
                    .filter(|(key, _)| {
                        !KNOWN_KEYS.contains(&key.as_str()) && !RETIRED_KEYS.contains(&key.as_str())
                    })
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let connected: BTreeMap<String, WayIn> = value
            .get("connected")
            .and_then(Value::as_object)
            .map(|apps| {
                apps.iter()
                    .filter(|(key, _)| APP_KEYS.contains(&key.as_str()))
                    .filter_map(|(key, way)| {
                        Some((key.clone(), way.as_str().and_then(WayIn::from_key)?))
                    })
                    .collect()
            })
            .unwrap_or_default();
        McpSettings {
            enabled,
            notes_access,
            allow_tasks,
            allow_timer,
            allow_trash,
            allowlist_tag,
            ask_level: value
                .get("ask_level")
                .and_then(Value::as_str)
                .and_then(AskLevel::from_key)
                .unwrap_or_default(),
            connections,
            connected,
            connected_home: value
                .get("connected_home")
                .and_then(Value::as_str)
                .filter(|home| !home.trim().is_empty())
                .map(str::to_owned),
            shared_notes_tagged: value
                .get("shared_notes_tagged")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            connected_exe: value
                .get("connected_exe")
                .and_then(Value::as_str)
                .filter(|exe| !exe.trim().is_empty())
                .map(str::to_owned),
            unparsed_connections,
            extra,
        }
    }

    pub fn to_json_value(&self) -> Value {
        let mut out = json!({
            "enabled": self.enabled,
            "notes_access": self.notes_access.key(),
            "allow_tasks": self.allow_tasks,
            "allow_timer": self.allow_timer,
            "allow_trash": self.allow_trash,
            "allowlist_tag": self.allowlist_tag,
            "ask_level": self.ask_level.key(),
            "connections": self
                .connections
                .iter()
                .map(|(key, connection)| (key.clone(), connection.to_json()))
                .collect::<serde_json::Map<String, Value>>(),
            "connected": self
                .connected
                .iter()
                .map(|(key, way)| (key.clone(), json!(way.key())))
                .collect::<serde_json::Map<String, Value>>(),
            "connected_home": self.connected_home,
            "shared_notes_tagged": self.shared_notes_tagged,
            "connected_exe": self.connected_exe,
        });
        if let Some(obj) = out.as_object_mut() {
            if !self.unparsed_connections.is_empty() {
                obj.insert(
                    "unparsed_connections".into(),
                    json!(self.unparsed_connections),
                );
            }
            for (key, value) in &self.extra {
                obj.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        out
    }

    /// Writes `mcp.json` atomically inside `data_dir`.
    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        let _ = std::fs::create_dir_all(data_dir);
        let pretty = serde_json::to_string_pretty(&self.to_json_value())
            .unwrap_or_else(|_| self.to_json_value().to_string());
        flumen_store::write_atomic(&Self::file_path(data_dir), pretty.as_bytes())
    }
}

/// A new random token: 32 random bytes from Windows' generator, as hex.
pub fn random_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    use windows::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut bytes = [0u8; 32];
    // SAFETY: the buffer is 32 bytes long, and no algorithm handle is
    // needed with the system's preferred generator.
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        // Still nothing another process could guess: the standard
        // library's hash keys come from the system's randomness too.
        for (ix, chunk) in bytes.chunks_mut(8).enumerate() {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_usize(ix);
            chunk.copy_from_slice(&hasher.finish().to_le_bytes());
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The command an AI app's config runs to reach Flumen: this `flumen.exe`
/// with `--mcp`. Nothing else is installed for MCP; connecting an app in
/// Settings is the only step that registers it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct McpCommand {
    pub exe: PathBuf,
    pub args: Vec<String>,
}

/// The argument that starts `flumen.exe` as the MCP bridge.
pub const MCP_ARG: &str = "--mcp";

pub fn mcp_command() -> McpCommand {
    McpCommand {
        exe: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("flumen.exe")),
        args: vec![MCP_ARG.to_owned()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_are_disabled_and_safe() {
        let s = McpSettings::default();
        assert!(!s.enabled);
        assert_eq!(s.notes_access, NotesAccess::ReadOnly);
        assert!(!s.allow_tasks);
        assert!(!s.allow_timer);
        assert!(!s.allow_trash && !s.can_trash());
        assert_eq!(s.allowlist_tag, "ai");
    }

    #[test]
    fn only_a_missing_or_whole_file_is_safe_to_save_over() {
        let dir = std::env::temp_dir().join(format!(
            "flumen-mcp-settings-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(McpSettings::safe_to_save_loaded(&dir), "missing");
        let file = McpSettings::file_path(&dir);
        std::fs::write(&file, br#"{"enabled": true, "notes_access": "read_write""#).unwrap();
        assert!(!McpSettings::safe_to_save_loaded(&dir), "a typo");
        assert_eq!(McpSettings::load(&dir), McpSettings::default());
        std::fs::write(&file, b"[1]").unwrap();
        assert!(!McpSettings::safe_to_save_loaded(&dir), "not an object");
        std::fs::write(&file, br#"{"enabled": true}"#).unwrap();
        assert!(McpSettings::safe_to_save_loaded(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_round_trip_and_invalid_tag_fallback() {
        let original = McpSettings {
            enabled: true,
            notes_access: NotesAccess::ReadWrite,
            allow_tasks: true,
            allow_timer: true,
            allow_trash: true,
            allowlist_tag: "llm-shared".into(),
            ask_level: AskLevel::Every,
            connections: BTreeMap::from([
                (
                    "claude".to_owned(),
                    ConnectionSettings {
                        way: Some(WayIn::Command),
                    },
                ),
                ("claude-desktop".to_owned(), ConnectionSettings::default()),
            ]),
            connected: BTreeMap::from([
                ("claude".to_owned(), WayIn::Command),
                ("claude-desktop".to_owned(), WayIn::Mcp),
            ]),
            connected_home: Some(r"C:\Users\me".into()),
            shared_notes_tagged: true,
            connected_exe: Some("C:/Flumen/flumen.exe".into()),
            unparsed_connections: BTreeMap::new(),
            extra: serde_json::Map::new(),
        };
        let bytes = serde_json::to_vec(&original.to_json_value()).unwrap();
        assert_eq!(McpSettings::from_json_bytes(&bytes), original);
        assert!(original.can_trash());
        // The switch does nothing unless notes can be edited.
        let read_only = McpSettings {
            notes_access: NotesAccess::ReadOnly,
            ..original.clone()
        };
        assert!(!read_only.can_trash());
        // An older mcp.json without the switch reads as off.
        let older = br#"{"enabled":true,"notes_access":"read_write"}"#;
        assert!(!McpSettings::from_json_bytes(older).can_trash());

        let blank_tag = br#"{"enabled":true,"allowlist_tag":"   "}"#;
        let parsed = McpSettings::from_json_bytes(blank_tag);
        assert_eq!(parsed.allowlist_tag, "ai");
        assert!(parsed.enabled);
    }

    #[test]
    fn connections_load_empty_from_an_older_file_and_take_defaults_for_bad_fields() {
        let older = br#"{"enabled":true,"notes_access":"read_write"}"#;
        assert!(McpSettings::from_json_bytes(older).connections.is_empty());

        let odd = br#"{"enabled":true,"future":1,"connections":{
            "codex":{"way":"carrier pigeon","project":"   ","strict":"yes","later":[1]},
            "cursor":{"way":"mcp","project":" Projects/Flumen ","strict":true,"asks":"Projects/Atlas"},
            "pi":"not an object",
            "":{"strict":true}
        }}"#;
        let parsed = McpSettings::from_json_bytes(odd);
        assert!(parsed.enabled, "unknown keys are no error");
        assert_eq!(parsed.connections.len(), 2);
        // What it can't read it keeps, so a save loses nothing.
        assert_eq!(parsed.unparsed_connections["pi"], json!("not an object"));
        assert_eq!(parsed.extra["future"], json!(1));
        assert_eq!(parsed.connections["codex"], ConnectionSettings::default());
        assert_eq!(
            parsed.connections["cursor"],
            ConnectionSettings {
                way: Some(WayIn::Mcp),
            }
        );
        let saved = serde_json::to_vec(&parsed.to_json_value()).unwrap();
        assert_eq!(McpSettings::from_json_bytes(&saved), parsed);
        let again: Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(again["future"], json!(1), "an unknown key outlasts a save");
        assert_eq!(again["unparsed_connections"]["pi"], json!("not an object"));
        // What older versions wrote for Strict and the project is dropped.
        assert_eq!(again["connections"]["cursor"], json!({ "way": "mcp" }));
        assert!(APP_KEYS.contains(&"gemini-cli") && APP_KEYS.contains(&"copilot"));
    }

    #[test]
    fn retired_codes_and_adopted_apps_are_read_past_and_not_written_back() {
        let older = br#"{"enabled":true,"connected":{"claude":"mcp"},
            "codes":{"claude":"cccccccccccccccccccccccccccccccccccccccccccccccc"},
            "adopted":["claude"]}"#;
        let parsed = McpSettings::from_json_bytes(older);
        assert!(parsed.enabled);
        assert_eq!(parsed.connected["claude"], WayIn::Mcp);
        assert!(parsed.extra.is_empty());
        let saved = parsed.to_json_value();
        assert!(saved.get("codes").is_none() && saved.get("adopted").is_none());
        // Random tokens are long and differ.
        let (a, b) = (random_token(), random_token());
        assert!(a.len() == 64 && a != b);
    }
}
