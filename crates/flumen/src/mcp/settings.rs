//! Persisted settings for the opt-in Local AI (MCP) bridge.
//!
//! Stored in `<data_dir>/mcp.json` (atomic write) so the `flumen.exe --mcp`
//! stdio bridge can check whether MCP is enabled before deciding whether to
//! launch Flumen silently in the tray, without touching the `EXCLUSIVE` SQLite
//! database.

use crate::i18n::tr;
use std::collections::{BTreeMap, BTreeSet};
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
    /// Crucial ones: a rewrite or delete, a Skill, risky text, a move.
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
            AskLevel::Crucial => tr("Ask for crucial ones"),
            AskLevel::Every => tr("Ask for every change"),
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
            NotesAccess::ReadOnly => tr("Read only"),
            NotesAccess::ReadWrite => tr("Read & Edit/Create"),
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
    /// The project folder's path, as `Projects/Flumen`. `None`: taken from
    /// the name of the folder the app works in.
    pub project: Option<String>,
    /// The app sees nothing outside its project.
    pub strict: bool,
    /// The project a strict app with none set asked for, by the folder its
    /// first call worked in, as `Projects/Atlas`. It sees nothing until
    /// the user allows it, or picks another, in Settings.
    pub asks: Option<String>,
}

impl ConnectionSettings {
    /// A connection from its `mcp.json` value; a field that is missing or
    /// of the wrong kind takes its default, except `strict`, which a value
    /// that isn't `true` or `false` turns on, so a damaged file never
    /// widens what an app sees.
    fn from_json(value: &Value) -> ConnectionSettings {
        ConnectionSettings {
            way: value
                .get("way")
                .and_then(Value::as_str)
                .and_then(WayIn::from_key),
            project: value
                .get("project")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(str::to_owned),
            strict: match value.get("strict") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(strict)) => *strict,
                Some(_) => true,
            },
            asks: value
                .get("asks")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(str::to_owned),
        }
    }

    fn to_json(&self) -> Value {
        let mut out = json!({
            "way": self.way.map(WayIn::key),
            "project": self.project,
            "strict": self.strict,
        });
        if let Some(asks) = &self.asks {
            out["asks"] = json!(asks);
        }
        out
    }
}

/// Opt-in Local AI (MCP) settings. Off by default.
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
    /// Apps in `connected` that Flumen found set up by MCP before M31 and
    /// took as connected without writing a file. Connect leaves their files
    /// as they are until the user switches, updates, or disconnects one.
    pub adopted: BTreeSet<String>,
    /// The one pass that tags every note already in a shared folder ran
    /// (M31c), so it never runs again.
    pub shared_notes_tagged: bool,
    /// Each connected app's connection code, by key: a random secret
    /// Connect writes only into that app's own config. A request that
    /// carries it is that app's, whatever app it names; one that doesn't
    /// can't take a connection's scope by naming it (see `Client`).
    pub codes: BTreeMap<String, String>,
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

/// The keys of `mcp.json` this Flumen reads; the rest go to `extra`.
const KNOWN_KEYS: [&str; 15] = [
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
    "adopted",
    "shared_notes_tagged",
    "codes",
    "connected_exe",
    "unparsed_connections",
];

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
            adopted: BTreeSet::new(),
            shared_notes_tagged: false,
            codes: BTreeMap::new(),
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
        let codes = value
            .get("codes")
            .and_then(Value::as_object)
            .map(|apps| {
                apps.iter()
                    .filter(|(key, _)| APP_KEYS.contains(&key.as_str()))
                    .filter_map(|(key, code)| {
                        let code = code.as_str()?.trim();
                        // A code too short to be one Flumen made proves nothing.
                        (code.len() >= CODE_MIN).then(|| (key.clone(), code.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let extra = value
            .as_object()
            .map(|all| {
                all.iter()
                    .filter(|(key, _)| !KNOWN_KEYS.contains(&key.as_str()))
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
        let adopted = value
            .get("adopted")
            .and_then(Value::as_array)
            .map(|keys| {
                keys.iter()
                    .filter_map(Value::as_str)
                    .filter(|key| connected.get(*key) == Some(&WayIn::Mcp))
                    .map(str::to_owned)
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
            adopted,
            shared_notes_tagged: value
                .get("shared_notes_tagged")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            codes,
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
            "adopted": self.adopted,
            "shared_notes_tagged": self.shared_notes_tagged,
            "codes": self.codes,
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

    /// Whether any connection is held to its project. Only then can a
    /// request that doesn't prove its app see less than the app it names:
    /// with none strict, every connection sees every shared note.
    pub fn any_strict(&self) -> bool {
        self.connections.values().any(|c| c.strict)
    }

    /// Gives every connected app a connection code it lacks, and drops the
    /// codes of apps no longer connected. Returns whether anything changed.
    pub fn ensure_codes(&mut self, new_code: &mut dyn FnMut() -> String) -> bool {
        let before = self.codes.clone();
        let connected = &self.connected;
        self.codes.retain(|key, _| connected.contains_key(key));
        for key in self.connected.keys() {
            if !self.codes.contains_key(key) {
                self.codes.insert(key.clone(), new_code());
            }
        }
        self.codes != before
    }

    /// The app whose connection code `code` is, if any.
    pub fn app_for_code(&self, code: &str) -> Option<&str> {
        let code = code.trim();
        if code.len() < CODE_MIN {
            return None;
        }
        self.codes
            .iter()
            .find(|(_, own)| same_secret(own.as_bytes(), code.as_bytes()))
            .map(|(key, _)| key.as_str())
    }

    /// Writes `mcp.json` atomically inside `data_dir`.
    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        let _ = std::fs::create_dir_all(data_dir);
        let pretty = serde_json::to_string_pretty(&self.to_json_value())
            .unwrap_or_else(|_| self.to_json_value().to_string());
        flumen_store::write_atomic(&Self::file_path(data_dir), pretty.as_bytes())
    }
}

/// The shortest connection code Flumen takes as one it made.
pub const CODE_MIN: usize = 32;

/// The environment variable that gives the `flumen` command its app's
/// connection code, set by the app's own config (Claude Code's
/// `settings.json`). It names no KEY or TOKEN, which some apps keep out of
/// the commands they run.
pub const CODE_ENV: &str = "FLUMEN_CONNECTION";

/// Turns Strict off for the app `key`, which is no longer set up; its other
/// connection settings stay for when it is again.
pub fn clear_strict(settings: &mut McpSettings, key: &str) {
    if let Some(connection) = settings.connections.get_mut(key) {
        connection.strict = false;
        connection.asks = None;
        if *connection == ConnectionSettings::default() {
            settings.connections.remove(key);
        }
    }
}

/// A new connection code: 32 random bytes from Windows' generator, as hex.
pub fn new_code() -> String {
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

/// Whether two secrets are the same, taking as long whatever their bytes.
fn same_secret(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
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
                        project: Some("Projects/Flumen".into()),
                        strict: true,
                        asks: None,
                    },
                ),
                ("claude-desktop".to_owned(), ConnectionSettings::default()),
            ]),
            connected: BTreeMap::from([
                ("claude".to_owned(), WayIn::Command),
                ("claude-desktop".to_owned(), WayIn::Mcp),
            ]),
            connected_home: Some(r"C:\Users\me".into()),
            adopted: BTreeSet::from(["claude-desktop".to_owned()]),
            shared_notes_tagged: true,
            codes: BTreeMap::from([("claude".to_owned(), "c".repeat(64))]),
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
            "cursor":{"way":"mcp","project":" Projects/Flumen "},
            "pi":"not an object",
            "":{"strict":true}
        }}"#;
        let parsed = McpSettings::from_json_bytes(odd);
        assert!(parsed.enabled, "unknown keys are no error");
        assert_eq!(parsed.connections.len(), 2);
        // What it can't read it keeps, so a save loses nothing.
        assert_eq!(parsed.unparsed_connections["pi"], json!("not an object"));
        assert_eq!(parsed.extra["future"], json!(1));
        assert_eq!(
            parsed.connections["codex"],
            ConnectionSettings {
                strict: true,
                ..ConnectionSettings::default()
            },
            "a strict that isn't a bool fails closed"
        );
        assert_eq!(
            parsed.connections["cursor"],
            ConnectionSettings {
                way: Some(WayIn::Mcp),
                project: Some("Projects/Flumen".into()),
                strict: false,
                asks: None,
            }
        );
        let saved = serde_json::to_vec(&parsed.to_json_value()).unwrap();
        assert_eq!(McpSettings::from_json_bytes(&saved), parsed);
        let again: Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(again["future"], json!(1), "an unknown key outlasts a save");
        assert_eq!(again["unparsed_connections"]["pi"], json!("not an object"));
        assert!(APP_KEYS.contains(&"gemini-cli") && APP_KEYS.contains(&"copilot"));
    }

    #[test]
    fn connection_codes_follow_the_connected_apps_and_name_only_their_own() {
        let mut settings = McpSettings::default();
        let mut n = 0;
        let mut next = || {
            n += 1;
            format!("{n:064}")
        };
        settings.connected.insert("claude".into(), WayIn::Command);
        settings.connected.insert("codex".into(), WayIn::Mcp);
        assert!(settings.ensure_codes(&mut next));
        assert!(!settings.ensure_codes(&mut next), "nothing new");
        let claude = settings.codes["claude"].clone();
        assert_eq!(settings.app_for_code(&claude), Some("claude"));
        assert_eq!(
            settings.app_for_code(&format!(" {claude} ")),
            Some("claude")
        );
        assert_eq!(settings.app_for_code("short"), None);
        assert_eq!(settings.app_for_code(&"9".repeat(64)), None);
        // Disconnected, its code goes, so an old config proves nothing.
        settings.connected.remove("claude");
        assert!(settings.ensure_codes(&mut next));
        assert_eq!(settings.app_for_code(&claude), None);
        // Codes outlast a save; a short or unknown one is dropped on load.
        let mut raw = settings.to_json_value();
        raw["codes"]["pi"] = json!("abc");
        raw["codes"]["nobody"] = json!("x".repeat(64));
        let loaded = McpSettings::from_json_bytes(&serde_json::to_vec(&raw).unwrap());
        assert_eq!(loaded.codes, settings.codes);
        // Real codes are long and differ.
        let (a, b) = (new_code(), new_code());
        assert!(a.len() == 64 && a != b);
    }

    #[test]
    fn strict_goes_with_the_app_and_the_rest_stays() {
        let mut settings = McpSettings::default();
        settings.connections.insert(
            "claude".into(),
            ConnectionSettings {
                strict: true,
                ..ConnectionSettings::default()
            },
        );
        let atlas = ConnectionSettings {
            project: Some("Projects/Atlas".into()),
            strict: true,
            ..ConnectionSettings::default()
        };
        settings.connections.insert("codex".into(), atlas);
        clear_strict(&mut settings, "claude");
        clear_strict(&mut settings, "codex");
        clear_strict(&mut settings, "pi");
        assert!(!settings.connections.contains_key("claude"));
        assert_eq!(
            settings.connections["codex"],
            ConnectionSettings {
                project: Some("Projects/Atlas".into()),
                ..ConnectionSettings::default()
            }
        );
        assert!(!settings.any_strict());
    }
}
