//! Stable roles are independent of their displayed folder names.
use super::{
    Call, Host,
    places::{Naming, Places, Quick},
};
use crate::shell::AppLibrary;
use flumen_model::{AiScope, PageOp};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

const MARK: &str = "Flumen workspace v1";
type Map = BTreeMap<String, String>;
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Workspace {
    pub preset: String,
    pub paths: Map,
    pub folders: Vec<String>,
    pub project_folders: Vec<String>,
    pub pages: Map,
    pub project_pages: Map,
    pub naming: Map,
    pub languages: Map,
    pub templates: Map,
    pub rules: Vec<String>,
    pub repositories: Map,
    pub detection: String,
    pub logging: String,
    pub quick_mode: String,
    pub create: String,
    pub capitalization: String,
    pub archive: String,
}
const ROOT: [&str; 3] = ["projects", "topics", "quick"];
const PROJECT: [&str; 6] = [
    "plans",
    "research",
    "decisions",
    "diagrams",
    "log",
    "roadmap",
];
pub(super) fn valid(path: &str) -> Result<(), String> {
    let mut parts = path.split('/');
    if path.len() > 480
        || parts.clone().count() > 12
        || parts.clone().any(|part| {
            part.trim() != part
                || part.is_empty()
                || part.chars().all(|c| c == '.')
                || part.contains('\\')
                || flumen_model::folder_name(part).as_deref() != Some(part)
        })
        || matches!(
            parts.next().unwrap_or("").to_lowercase().as_str(),
            "preferences" | "skills" | "index"
        )
    {
        return Err(format!("workspace: invalid or protected path {path:?}"));
    }
    Ok(())
}
impl Workspace {
    pub fn parse(raw: &Value) -> Result<Self, String> {
        let mut w: Self =
            serde_json::from_value(raw.clone()).map_err(|e| format!("workspace: {e}"))?;
        if raw.to_string().len() > 16000 || raw.to_string().contains("```") {
            return Err("workspace: use plain text under 16 KB without fence markers".into());
        }
        let defaults = match w.preset.as_str() {
            "" | "default" | "custom" => ["Projects", "Topics", "Quick notes", "Archive"],
            "minimal" => ["Work", "Notes", "Inbox", "Archive"],
            "project-based" => ["Work/Projects", "Knowledge", "Inbox", "Archive"],
            "knowledge-base" => ["Projects", "Library", "Inbox", "Archive"],
            "para" => ["Projects", "Resources", "Inbox", "Archives"],
            _ => return Err(
                "workspace.preset: default, minimal, project-based, knowledge-base, para or custom"
                    .into(),
            ),
        };
        if w.preset.is_empty() {
            w.preset = "custom".into()
        }
        if w.preset == "para" && !w.folders.iter().any(|v| v == "Areas") {
            w.folders.push("Areas".into())
        }
        if w.preset == "knowledge-base" {
            w.paths
                .entry("research".into())
                .or_insert("/Library/Research".into());
        }
        if w.preset == "minimal" && w.logging.is_empty() {
            w.logging = "manual".into()
        }
        if w.archive.is_empty() {
            w.archive = defaults[3].into()
        }
        for (role, path) in ROOT
            .into_iter()
            .zip(defaults)
            .chain(PROJECT.into_iter().zip([
                "Plans",
                "Research",
                "Decisions",
                "Diagrams",
                "Log",
                "Roadmap",
            ]))
        {
            w.paths.entry(role.into()).or_insert(path.into());
        }
        for (value, default) in [
            (&mut w.logging, "auto"),
            (&mut w.detection, "repository"),
            (&mut w.quick_mode, "individual"),
            (&mut w.create, "on_demand"),
            (&mut w.capitalization, "preserve"),
        ] {
            if value.is_empty() {
                *value = default.into()
            }
        }
        for (value, options) in [
            (&w.logging, "auto manual off central"),
            (&w.detection, "repository manual mapped"),
            (&w.quick_mode, "individual daily scratch"),
            (&w.capitalization, "preserve upper lower sentence"),
            (&w.create, "now on_demand"),
        ] {
            if !value.is_empty() && !options.split_whitespace().any(|v| v == value) {
                return Err(format!("workspace: invalid {value:?}, choose {options}"));
            }
        }
        if w.logging == "central" && !w.paths["log"].starts_with('/') {
            w.paths.insert("log".into(), format!("/{}", w.paths["log"]));
        }
        for (key, value) in &w.paths {
            if !ROOT.contains(&key.as_str()) && !PROJECT.contains(&key.as_str()) {
                return Err(format!("workspace.paths: unknown role {key}"));
            }
            valid(if PROJECT.contains(&key.as_str()) {
                value.strip_prefix('/').unwrap_or(value)
            } else {
                value
            })?;
        }
        for path in w
            .folders
            .iter()
            .chain(&w.project_folders)
            .chain(w.pages.keys())
            .chain(w.project_pages.keys())
            .chain(w.repositories.values())
            .chain([&w.archive])
        {
            valid(path)?;
        }

        for central in [true, false] {
            let mut files = std::collections::BTreeSet::new();
            let mut dirs = std::collections::BTreeSet::new();
            let (extra, pages) = if central {
                (&w.folders, &w.pages)
            } else {
                (&w.project_folders, &w.project_pages)
            };
            for dir in extra {
                dirs.insert(dir.to_lowercase());
            }
            if central {
                dirs.insert(w.archive.to_lowercase());
            }
            for page in pages.keys() {
                if !files.insert(page.to_lowercase()) {
                    return Err(format!("workspace: duplicate page {page}"));
                }
            }
            for (role, path) in &w.paths {
                if (ROOT.contains(&role.as_str()) || path.starts_with('/')) != central {
                    continue;
                }
                let path = path.trim_start_matches('/').to_lowercase();
                if matches!(role.as_str(), "log" | "roadmap") {
                    if !files.insert(path.clone()) {
                        return Err(format!("workspace: duplicate page {path}"));
                    }
                } else {
                    dirs.insert(path);
                }
            }
            for file in &files {
                let child = format!("{file}/");
                if dirs.contains(file) || dirs.iter().chain(&files).any(|p| p.starts_with(&child)) {
                    return Err(format!("workspace: page and folder collide at {file}"));
                }
            }
        }
        for (key, p) in &w.naming {
            if ![
                "plan", "research", "diagram", "quick", "topic", "page", "decision",
            ]
            .contains(&key.as_str())
                || p.contains(['/', '\\'])
                || p.chars().any(char::is_control)
                || p.matches("{title}").count() != 1
            {
                return Err(format!(
                    "workspace.naming.{key}: use one {{title}} and optional {{date}}"
                ));
            }
            if key == "decision" {
                w.numbering()?;
            } else if p
                .replace("{title}", "")
                .replace("{date}", "")
                .contains(['{', '}'])
            {
                return Err(format!("workspace.naming.{key}: unknown placeholder"));
            }
        }
        for (key, template) in &w.templates {
            let fields = match key.as_str() {
                "plan" => &["goal", "steps", "open_questions"][..],
                "decision" => &["context", "options", "decision", "consequences"][..],
                "research" => &["question", "findings", "sources"][..],
                _ => return Err(format!("workspace.templates: invalid kind {key}")),
            };
            let mut rest = template.clone();
            for f in fields {
                let token = format!("{{{f}}}");
                if template.matches(&token).count() != 1 {
                    return Err(format!("workspace.templates.{key}: include {token} once"));
                }
                rest = rest.replace(&token, "");
            }
            if rest.contains(['{', '}']) {
                return Err("workspace.templates: unknown field".into());
            }
        }
        if w.rules
            .iter()
            .chain(w.languages.values())
            .any(|line| line.trim().is_empty() || line.contains(['\n', '\r']))
        {
            return Err("workspace: use one line per rule or language".into());
        }
        Ok(w)
    }
    pub fn numbering(&self) -> Result<Naming, String> {
        if !self.naming.contains_key("decision") {
            return Ok(Naming::default());
        }
        let bad = "workspace.naming.decision: use ADR-{number:3} {title}";
        let (prefix, rest) = self.naming["decision"].split_once("{number:").ok_or(bad)?;
        let (digits, end) = rest.split_once('}').ok_or(bad)?;
        let width = digits
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=8).contains(n))
            .ok_or(bad)?;
        let separator = end.strip_suffix("{title}").ok_or(bad)?;
        if prefix.contains(['{', '}']) || separator.is_empty() || separator.contains(['{', '}']) {
            return Err(bad.into());
        }
        Ok(Naming {
            prefix: prefix.into(),
            width,
            first: 1,
            separator: separator.into(),
        })
    }
    pub fn apply(&self, p: &mut Places) {
        p.projects = self.paths["projects"].clone();
        p.topics = self.paths["topics"].clone();
        p.quick = if self.quick_mode == "scratch" {
            Quick::Scratch
        } else {
            Quick::Folder(self.paths["quick"].clone())
        };
        p.plans = self.paths["plans"].clone();
        p.decisions = self.paths["decisions"].clone();
        p.research = self.paths["research"].clone();
        p.diagrams = self.paths["diagrams"].clone();
        p.log = self.paths["log"].clone();
        p.roadmap = self.paths["roadmap"].clone();
        p.naming = if self.naming.contains_key("decision") {
            self.numbering().expect("validated numbering")
        } else {
            Naming::default()
        };
        p.named = true;
    }
    pub fn title(&self, kind: &str, title: &str, date: &str) -> String {
        let title = match self.capitalization.as_str() {
            "lower" => title.to_lowercase(),
            "upper" => title.to_uppercase(),
            "sentence" => {
                let mut chars = title.chars();
                chars
                    .next()
                    .map(|c| format!("{}{}", c.to_uppercase(), chars.as_str()))
                    .unwrap_or_default()
            }
            _ => title.to_owned(),
        };
        self.naming
            .get(kind)
            .filter(|_| kind != "decision")
            .map_or_else(
                || title.clone(),
                |p| p.replace("{date}", date).replace("{title}", &title),
            )
    }
    pub fn details(&self) -> Value {
        let mut v = serde_json::to_value(self).expect("workspace");
        v.as_object_mut()
            .expect("a workspace serializes to an object")
            .retain(|_, x| match x {
                Value::String(s) => !s.is_empty(),
                Value::Array(a) => !a.is_empty(),
                Value::Object(o) => !o.is_empty(),
                _ => true,
            });
        v
    }
    pub fn index_markdown(
        &self,
        today: &str,
        version: u32,
        l: &super::locale::Labels,
        custom: &[String],
    ) -> String {
        let mut lines = vec![
            if l.code == "en" {
                "How AI apps keep their notes in Flumen. Read this before you save a note."
                    .to_owned()
            } else {
                l.home.to_owned()
            },
            String::new(),
        ];
        if !custom.is_empty() {
            lines.extend(custom.iter().cloned());
            lines.push(String::new());
        }
        lines.push("## Places".into());
        lines.push(format!("- Projects: {}", self.paths["projects"]));
        lines.push(format!("- Topics: {}", self.paths["topics"]));
        if self.quick_mode == "scratch" {
            lines.push("- Quick notes: scratch (no folder)".into());
        } else {
            lines.push(format!("- Quick notes: {}", self.paths["quick"]));
        }
        lines.push(format!("- Archive: {}", self.archive));
        let decision_example = self
            .numbering()
            .ok()
            .map(|n| n.title(1, "Title"))
            .unwrap_or_else(|| "0001 Title".into());
        lines.push(format!(
            "- In a project: Index, {}, {}",
            self.paths["roadmap"], self.paths["log"]
        ));
        lines.push(format!("- Plans: {}", self.paths["plans"]));
        lines.push(format!(
            "- Decisions: {}, named {decision_example}",
            self.paths["decisions"]
        ));
        lines.push(format!("- Research: {}", self.paths["research"]));
        lines.push(format!("- Diagrams: {}", self.paths["diagrams"]));
        lines.push(String::new());
        let mode = format!(
            "Preset: {} · Logging: {} · Quick notes: {} · Detection: {} · Create: {}",
            self.preset, self.logging, self.quick_mode, self.detection, self.create
        );
        lines.push(mode);
        if !self.rules.is_empty() {
            lines.push(String::new());
            lines.push(format!("## {}", l.preferences));
            for rule in &self.rules {
                lines.push(format!("- {rule}"));
            }
        }
        lines.push(String::new());
        lines.push(format!("Flumen setup {version}, {today}."));
        lines.join("\n")
    }
    fn markdown(&self) -> String {
        let mut lines = vec![MARK.to_owned(), self.details().to_string()];
        for (key, path) in &self.paths {
            lines.push(format!("{key} → {path}"))
        }
        for (key, pattern) in &self.naming {
            lines.push(format!("{key} → {pattern}"))
        }
        lines.push(format!("archive → {}", self.archive));
        lines.push(format!(
            "logging → {} · quick → {} · detection → {} · create → {}",
            self.logging, self.quick_mode, self.detection, self.create
        ));
        for (key, language) in &self.languages {
            lines.push(format!("{key} → {language}"))
        }
        lines.extend(self.rules.iter().cloned());
        format!("```\n{}\n```", lines.join("\n"))
    }
}

pub(in crate::mcp) fn instructions(
    lib: &AppLibrary,
    scope: &AiScope,
    mut lines: Vec<String>,
) -> Vec<String> {
    if let Some(w) = read(lib, scope) {
        lines.push(format!("Custom workspace. Read context for destinations, languages and rules before saving. Logging: {}.",if w.logging.is_empty(){"auto"}else{&w.logging}));
    }
    lines
}
pub(super) fn read(lib: &AppLibrary, scope: &AiScope) -> Option<Workspace> {
    let id = lib.ai_home_index(lib.ai_home(scope), scope)?;
    let doc = lib.document(id)?;
    let data = doc.iter().find_map(|(b, _)| {
        b.text()
            .strip_prefix(MARK)?
            .strip_prefix('\n')?
            .lines()
            .next()
    })?;
    Workspace::parse(&serde_json::from_str(data).ok()?).ok()
}
pub(super) fn save(host: &mut impl Host, call: &Call, w: &Workspace) -> Result<(), String> {
    let now = host.now();
    let scope = &call.scope;
    let id = host
        .lib(|lib| lib.ai_home_index(lib.ai_home(scope), scope))
        .ok_or("workspace: missing home Index")?;
    super::keep_before(host, id);
    host.lib_mut(|lib| {
        let doc = lib.document(id).ok_or("workspace: could not read Index")?;
        let old = doc
            .iter()
            .find(|(b, _)| b.text().starts_with("Flumen workspace v1\n"))
            .map(|(b, _)| b.id());
        let anchor = old
            .or_else(|| doc.iter().last().map(|(b, _)| b.id()))
            .ok_or("workspace: missing setup marker")?;
        let mut ops = vec![PageOp::InsertBlocks {
            at: flumen_model::InsertAt::Before(anchor),
            blocks: flumen_model::parse_markdown(&w.markdown()),
        }];
        if let Some(block_id) = old {
            ops.push(PageOp::RemoveBlock { block_id })
        }
        lib.ai_apply_page_ops(id, scope, None, ops, now)
            .map_err(|e| format!("workspace: {e:?}"))?;
        if read(lib, scope).is_none_or(|saved| saved.details() != w.details()) {
            return Err("workspace: configuration did not round-trip".into());
        }
        Ok::<(), String>(())
    })?;
    super::keep_after(host, call, id);
    Ok(())
}
impl Call {
    pub fn destination(&self, base: &str, path: &str) -> String {
        path.strip_prefix('/').map_or_else(
            || format!("{base}/{path}"),
            |p| format!("{}/{p}", self.home),
        )
    }
    pub fn language(&self, kind: &str, path: &str) -> Option<&str> {
        let langs = &self.workspace.as_ref()?.languages;
        if let Some(s) = langs.get(kind) {
            return Some(s);
        }
        let trimmed = path.trim_matches('/');
        let home = self.home.trim_matches('/');
        let mut folder = if trimmed.len() >= home.len()
            && trimmed.is_char_boundary(home.len())
            && trimmed[..home.len()].eq_ignore_ascii_case(home)
        {
            let rest = &trimmed[home.len()..];
            if rest.is_empty() {
                ""
            } else if let Some(after) = rest.strip_prefix('/') {
                after
            } else {
                trimmed
            }
        } else {
            trimmed
        };
        let find_ci = |target: &str| {
            langs
                .iter()
                .find(|(k, _)| k.trim_matches('/').eq_ignore_ascii_case(target))
                .map(|(_, v)| v.as_str())
        };
        if !folder.is_empty() {
            loop {
                if let Some(s) = find_ci(folder) {
                    return Some(s);
                }
                let Some((parent, _)) = folder.rsplit_once('/') else {
                    break;
                };
                folder = parent;
            }
        }
        langs.get("default").map(String::as_str)
    }
}
