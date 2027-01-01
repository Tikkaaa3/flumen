//! `flumen help` and `flumen help <tool>`, written from `tools/list` each
//! time, so they always match the tools Flumen offers now.

use serde_json::Value;

use crate::args::{first_required, properties};

const OPTIONS: &str = "\
Options:
  --json            print the whole reply as JSON, a picture as its file's path
  --out <file>      save a picture the tool sends back there (default: a temp file)
  --data-dir <dir>  the Flumen data folder (or set FLUMEN_DATA_DIR)
  --app <key>       the app to name in note history: claude, codex, antigravity,
                    opencode, gemini-cli, cursor, windsurf, copilot, pi, terminal

Values: numbers and true or false as typed, a list as a,b,c, JSON when it
starts with [ or {. In text typed here, \\n is a line break, unless the
text holds any other backslash or a drive path such as C:\\temp; then it
stays as typed. name=@file.md reads a file named with a dot or a slash, as
@plan.md or @./notes (@- reads stdin; @@ starts a value with a plain @; a
bare @word is text); a file .flumen-<letters and digits>.md or .json in the
current folder is deleted once the call is done. In names, - and _ are the
same.

Exit codes: 0 done, 1 the tool said error, 2 a usage error, 3 Flumen can't be
reached, AI apps are off in Flumen, or there is no Flumen data folder there.";

/// [`OPTIONS`] as this system needs them: a Mac has no drives.
pub fn options() -> String {
    match cfg!(target_os = "macos") {
        true => OPTIONS.replace(" or a drive path such as C:\\temp", ""),
        false => OPTIONS.to_owned(),
    }
}

pub const USAGE: &str = "\
Usage:
  flumen <tool> [value] [name=value ...]
  flumen help <tool>";

const OFF_TOOLS: &str = "A tool that is off in Flumen isn't listed. To turn it on, open Flumen, then Settings, AI apps.";

/// The tool list with one line per tool.
pub fn overview(tools: &[Value]) -> String {
    let mut out = String::from("flumen: your Flumen notes, for AI apps and you.\n\n");
    out.push_str(USAGE);
    out.push_str("\n\nTools:\n");
    let names: Vec<&str> = tools.iter().map(name).collect();
    let width = names.iter().map(|n| n.len()).max().unwrap_or(0);
    if tools.is_empty() {
        out.push_str("  (none: Flumen gives this connection no tools)\n");
    }
    for (tool, name) in tools.iter().zip(&names) {
        let summary = first_sentence(description(tool));
        out.push_str(&format!("  {name:<width$}  {summary}\n"));
    }
    out.push('\n');
    out.push_str(OFF_TOOLS);
    out.push_str("\nEvery tool also takes model=<your model's name>, for note history.");
    out.push_str("\nA reply with needs_confirmation: ask the user; only on a yes, run it again with confirm=<the token>.");
    out.push_str("\nRun flumen help <tool> for its arguments.\n\n");
    out.push_str(&options());
    out.push('\n');
    out
}

/// One tool: what it does, how to call it, one example, and each argument.
pub fn tool_help(tool: &Value) -> String {
    let name = name(tool);
    let mut out = format!("{name}: {}\n\n", description(tool).trim());
    let first = first_required(tool);
    let usage = match first {
        Some(first) => format!("flumen {name} <{first}> [name=value ...]"),
        None => format!("flumen {name} [name=value ...]"),
    };
    out.push_str(&format!("Usage: {usage}\n"));
    if let Some(example) = tool.get("example").and_then(Value::as_object) {
        out.push_str(&format!("Example: {}\n", example_call(name, example)));
    }
    let required: Vec<&str> = tool
        .get("inputSchema")
        .and_then(|s| s.get("required"))
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    // Every tool takes `model`, and each that writes `confirm`; the
    // overview says so once, and context, where an app gives the model
    // first, shows it.
    let props = properties(tool).map(|props| {
        let mut props = props.clone();
        if name != "context" {
            props.remove("model");
        }
        props.remove("confirm");
        props
    });
    match props {
        Some(props) if !props.is_empty() => {
            out.push_str("\nArguments:\n");
            argument_lines(&mut out, &props, &required, 1, &mut Vec::new());
        }
        _ => out.push_str("\nIt takes no arguments.\n"),
    }
    out
}

/// An example call as typed: each value as `name=value`, text in double
/// quotes, a list or an object as JSON in single quotes.
fn example_call(tool: &str, args: &serde_json::Map<String, Value>) -> String {
    let mut out = format!("flumen {tool}");
    for (key, value) in args {
        let shown = match value {
            Value::String(text) => format!("\"{}\"", text.replace('"', "\\\"")),
            Value::Array(_) | Value::Object(_) => format!("'{value}'"),
            other => other.to_string(),
        };
        out.push_str(&format!(" {key}={shown}"));
    }
    out
}

/// How deep an object's fields get lines of their own: a diagram's
/// `canvas` and the lists in it. The objects of a list, and anything
/// deeper, name their fields on the list's line, so one tool's help stays
/// short.
const MAX_DEPTH: usize = 2;

/// The field names the lines so far gave, by the argument they are of.
type Named = Vec<(String, Vec<String>)>;

/// One line per argument, required ones first in the schema's order, then
/// the rest. A plain object's fields follow on their own lines one level
/// in; a list of objects names its objects' fields on its line, leaving
/// out those its words name, or says it takes the fields of a list named
/// before.
fn argument_lines(
    out: &mut String,
    props: &serde_json::Map<String, Value>,
    required: &[&str],
    depth: usize,
    named: &mut Named,
) {
    let indent = "    ".repeat(depth - 1);
    let width = props.keys().map(String::len).max().unwrap_or(0);
    let mut ordered: Vec<(&String, &Value)> = props.iter().collect();
    ordered.sort_by_key(|(arg, _)| required.iter().position(|r| r == arg).unwrap_or(usize::MAX));
    for (arg, schema) in ordered {
        let mut line = format!("  {indent}{arg:<width$}  {}", kind(schema));
        let desc = schema
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim);
        let plain = is_object(schema);
        if (!plain || depth == MAX_DEPTH)
            && let Some(object) = object_of(schema)
        {
            line.push_str(&fields(arg, object, desc.unwrap_or(""), named));
        }
        if required.contains(&arg.as_str()) {
            line.push_str(", required");
        }
        if let Some(desc) = desc {
            line.push_str(". ");
            line.push_str(desc);
        }
        out.push_str(line.trim_end());
        out.push('\n');
        if plain
            && depth < MAX_DEPTH
            && let Some(fields) = schema.get("properties").and_then(Value::as_object)
            && !fields.is_empty()
        {
            let object = schema;
            let required: Vec<&str> = object
                .get("required")
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            argument_lines(out, fields, &required, depth + 1, named);
        }
    }
}

fn is_object(schema: &Value) -> bool {
    match schema.get("type") {
        Some(Value::String(t)) => t == "object",
        Some(Value::Array(list)) => list.iter().any(|t| t == "object"),
        _ => false,
    }
}

/// The object whose fields an argument takes: the argument itself, or
/// the items of a list of objects.
fn object_of(schema: &Value) -> Option<&Value> {
    if is_object(schema) {
        return Some(schema);
    }
    schema.get("items").filter(|item| is_object(item))
}

fn name(tool: &Value) -> &str {
    tool.get("name").and_then(Value::as_str).unwrap_or("?")
}

fn description(tool: &Value) -> &str {
    tool.get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// Up to the first full stop that ends a sentence, at most about 100 characters.
fn first_sentence(text: &str) -> String {
    let text = text.trim();
    let end = text
        .match_indices(". ")
        .map(|(i, _)| i + 1)
        .next()
        .unwrap_or(text.len());
    let sentence = &text[..end];
    if sentence.chars().count() <= 100 {
        return sentence.to_owned();
    }
    let cut: String = sentence.chars().take(97).collect();
    format!("{}...", cut.trim_end())
}

/// An argument's type in words.
fn kind(schema: &Value) -> String {
    let types: Vec<&str> = match schema.get("type") {
        Some(Value::String(t)) => vec![t.as_str()],
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let nullable = types.contains(&"null");
    let main = types.iter().copied().find(|t| *t != "null");
    let mut words = match main {
        Some("string") => match enum_values(schema) {
            Some(values) => format!("one of {values}"),
            None => "text".to_owned(),
        },
        Some("integer") => format!("whole number{}", range(schema)),
        Some("number") => format!("number{}", range(schema)),
        Some("boolean") => "true or false".to_owned(),
        Some("array") => {
            let item = schema.get("items").unwrap_or(&Value::Null);
            match item.get("type").and_then(Value::as_str) {
                Some("object") => "JSON list of objects".to_owned(),
                Some("integer") | Some("number") => "list of numbers, a,b,c".to_owned(),
                Some(_) => match enum_values(item) {
                    Some(values) => format!("list of {values}, a,b"),
                    None => "list, a,b,c".to_owned(),
                },
                // Items the list doesn't describe may be objects.
                None => "JSON list".to_owned(),
            }
        }
        Some("object") => "JSON object".to_owned(),
        _ => "value".to_owned(),
    };
    if nullable {
        words.push_str(" or null");
    }
    words
}

fn enum_values(schema: &Value) -> Option<String> {
    let values: Vec<String> = schema
        .get("enum")?
        .as_array()?
        .iter()
        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
        .collect();
    (!values.is_empty()).then(|| values.join(", "))
}

fn range(schema: &Value) -> String {
    let bound = |key| {
        schema
            .get(key)
            .filter(|v| v.is_number())
            .map(Value::to_string)
    };
    match (bound("minimum"), bound("maximum")) {
        (Some(lo), Some(hi)) => format!(", {lo} to {hi}"),
        (Some(lo), None) => format!(", at least {lo}"),
        (None, Some(hi)) => format!(", at most {hi}"),
        (None, None) => String::new(),
    }
}

/// An object's field names, so a JSON value can be written without the
/// schema: those its words `desc` don't name already, or, when an
/// argument named before takes them all, that argument.
fn fields(arg: &str, schema: &Value, desc: &str, named: &mut Named) -> String {
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return String::new();
    };
    let names: Vec<String> = props.keys().cloned().collect();
    if names.is_empty() {
        return String::new();
    }
    if let Some((other, _)) = named
        .iter()
        .find(|(_, known)| names.iter().all(|name| known.contains(name)))
    {
        return format!(" (the fields of {other})");
    }
    let said: Vec<&str> = desc
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .collect();
    let rest: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| !said.contains(name))
        .collect();
    named.push((arg.to_owned(), names.clone()));
    // A long list of names costs more than it helps: a call with a wrong
    // field is told every field there is.
    if rest.len() > NAMES_MAX {
        return format!(" ({} fields; a wrong one is told them all)", names.len());
    }
    match (rest.is_empty(), rest.len() < names.len()) {
        (true, _) => String::new(),
        (false, true) => format!(" (also {})", rest.join(", ")),
        (false, false) => format!(" ({})", rest.join(", ")),
    }
}

/// The most field names one line gives.
const NAMES_MAX: usize = 12;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::tests::{todays_tools, tool};

    #[test]
    fn the_options_name_a_drive_only_where_there_are_drives() {
        let options = options();
        if cfg!(target_os = "macos") {
            assert!(options.contains("any other backslash; then it"));
            assert!(!options.contains("drive") && !options.contains("C:"));
        } else {
            assert_eq!(options, OPTIONS);
        }
    }

    #[test]
    fn the_overview_lists_every_tool_with_one_line() {
        let tools = todays_tools();
        let text = overview(&tools);
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            assert!(
                text.lines().any(|l| l.trim_start().starts_with(name)),
                "{name} is listed"
            );
        }
        assert!(
            text.contains("Settings, AI apps"),
            "it says how to turn a tool on"
        );
        assert!(text.contains("Exit codes"));
        for line in text.lines() {
            assert!(line.chars().count() <= 140, "short lines: {line}");
        }
    }

    #[test]
    fn a_tools_help_shows_its_arguments_and_the_unnamed_one() {
        let text = tool_help(&tool("search_ai_notes"));
        assert!(text.starts_with("search_ai_notes: "), "{text}");
        assert!(text.contains("Usage: flumen search_ai_notes <query> [name=value ...]"));
        assert!(text.contains("query"));
        assert!(text.contains("text, required"), "{text}");
        assert!(text.contains("whole number, 1 to 100"), "{text}");
        assert!(text.contains("list, a,b,c"), "{text}");
        let crop = tool_help(&tool("read_image"));
        let line = crop
            .lines()
            .find(|l| l.trim_start().starts_with("crop"))
            .unwrap();
        assert!(line.contains("JSON object"), "{line}");
        // Its fields follow, one level in.
        for field in ["x", "y", "width", "height"] {
            assert!(
                crop.lines().any(
                    |l| l.starts_with(&format!("      {field} ")) && l.contains("whole number")
                ),
                "{field} in {crop}"
            );
        }
        let note = crop.find("\n  note_id").unwrap();
        assert!(
            note < crop.find("\n  image").unwrap(),
            "required first, in order"
        );
        assert!(crop.find("\n  image").unwrap() < crop.find("\n  crop").unwrap());
        let none = tool_help(&tool("list_ai_tags"));
        assert!(none.contains("It takes no arguments."), "{none}");
        assert!(none.contains("Usage: flumen list_ai_tags [name=value ...]"));
    }

    /// A diagram tool as Flumen lists it with `detail: "full"`.
    fn diagram_tools() -> (Value, Value) {
        use serde_json::json;
        let node = json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "A key lines in this call use" },
                "text": { "type": "string", "description": "Markdown" },
                "width": { "type": "number", "description": "Default 320" },
                "height": { "type": "number", "description": "Least height; its text can make it taller" },
                "background": { "type": "string" },
                "gradient": {
                    "type": ["object", "null"],
                    "description": "Runs the background into a second colour",
                    "properties": {
                        "to": { "type": "string" },
                        "direction": { "type": "string", "enum": ["down", "right"] }
                    }
                }
            }
        });
        let edge = json!({
            "type": "object",
            "properties": {
                "fromNode": { "type": "string" },
                "toNode": { "type": "string" },
                "dash": { "type": "string", "enum": ["solid", "dashed", "dotted"] }
            }
        });
        let create = json!({
            "name": "create_canvas",
            "description": "Make a note space.",
            "inputSchema": { "type": "object", "required": ["canvas"], "properties": {
                "canvas": { "type": "object", "properties": {
                    "nodes": { "type": "array", "items": node, "description": "Boxes" },
                    "edges": { "type": "array", "items": edge, "description": "Lines" }
                }},
                "title": { "type": "string" }
            }}
        });
        let edit = json!({
            "name": "edit_canvas",
            "description": "Change a note space.",
            "inputSchema": { "type": "object", "required": ["note"], "properties": {
                "note": { "type": "string" },
                "add_nodes": { "type": "array", "items": node, "description": "As in create_canvas" },
                "update_edges": { "type": "array", "items": {
                    "type": "object", "required": ["id"],
                    "properties": { "id": { "type": "string" }, "dash": edge["properties"]["dash"] }
                }},
                "pinned": { "type": "array", "description": "Ids to keep" },
                "remove": { "type": "array", "items": { "type": "string" } }
            }}
        });
        (create, edit)
    }

    #[test]
    fn a_diagram_tools_help_shows_the_fields_of_its_boxes_and_lines() {
        let (create, edit) = diagram_tools();
        let text = tool_help(&create);
        let line = |text: &str, start: &str| -> String {
            text.lines()
                .find(|l| l.starts_with(start))
                .unwrap_or_else(|| {
                    panic!(
                        "no line starting {start:?} in
{text}"
                    )
                })
                .to_owned()
        };
        // The fields in a line's parentheses that hold `one`, sorted. Their
        // order is the JSON's, which the app's UI crate changes (it turns on
        // serde_json's `preserve_order`) when both are built together.
        let fields = |line: &str, one: &str| -> Vec<String> {
            line.split('(')
                .skip(1)
                .filter_map(|rest| rest.split(')').next())
                .map(|group| {
                    let mut f: Vec<String> = group.split(", ").map(str::to_owned).collect();
                    f.sort();
                    f
                })
                .find(|f| f.iter().any(|x| x == one))
                .unwrap_or_else(|| panic!("no ({one}, ...) in {line}"))
        };
        assert!(line(&text, "  canvas ").contains("JSON object, required"));
        // A list of objects names its objects' fields on its own line.
        let nodes = line(&text, "      nodes ");
        assert!(
            nodes.contains("JSON list of objects (") && nodes.contains("). Boxes"),
            "{nodes}"
        );
        assert_eq!(
            fields(&nodes, "id"),
            ["background", "gradient", "height", "id", "text", "width"],
            "{nodes}"
        );
        let edges = line(&text, "      edges ");
        assert!(edges.contains("). Lines"), "{edges}");
        assert_eq!(
            fields(&edges, "dash"),
            ["dash", "fromNode", "toNode"],
            "{edges}"
        );
        assert!(!text.contains("          "), "no third level: {text}");
        assert!(line(&text, "  title ").contains("text"));

        let text = tool_help(&edit);
        let add = line(&text, "  add_nodes ");
        assert!(add.contains("JSON list of objects ("), "{add}");
        assert!(!add.contains("a,b,c"), "{add}");
        // A list whose fields another gave says so.
        let updates = line(&text, "  update_edges ");
        assert_eq!(fields(&updates, "dash"), ["dash", "id"], "{updates}");
        let pinned = line(&text, "  pinned ");
        assert!(
            pinned.contains("JSON list") && !pinned.contains("a,b,c"),
            "{pinned}"
        );
        assert!(line(&text, "  remove ").contains("list, a,b,c"));

        // The tool list stays one line per tool.
        let list = overview(&[create, edit]);
        assert!(!list.contains("gradient"), "{list}");
    }

    /// Flumen's full tool list today, which `flumen` tests run against.
    fn flumen_tools() -> Vec<Value> {
        let list: Value = serde_json::from_str(include_str!("../tests/tools-full.json")).unwrap();
        list["tools"].as_array().unwrap().clone()
    }

    #[test]
    fn every_tools_help_fits_1500_characters_with_one_example() {
        let tools = flumen_tools();
        assert!(tools.len() >= 19);
        let mut largest = (0, String::new());
        let mut over = vec![];
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            let text = tool_help(tool);
            let size = text.chars().count();
            eprintln!("help {name}: {size}");
            if size > 1_500 {
                over.push(format!("help {name} is {size} characters:\n{text}"));
            }
            let examples = text.lines().filter(|l| l.starts_with("Example: ")).count();
            assert_eq!(examples, 1, "help {name}:\n{text}");
            assert!(
                text.contains(&format!("Example: flumen {name} ")),
                "help {name}:\n{text}"
            );
            if size > largest.0 {
                largest = (size, name.to_owned());
            }
        }
        eprintln!("the largest help: {} at {}", largest.1, largest.0);
        assert!(over.is_empty(), "{}", over.join("\n\n"));
    }

    #[test]
    fn types_in_words() {
        use serde_json::json;
        assert_eq!(
            kind(&json!({"type": "string", "enum": ["a", "b"]})),
            "one of a, b"
        );
        assert_eq!(kind(&json!({"type": ["string", "null"]})), "text or null");
        assert_eq!(kind(&json!({"type": "boolean"})), "true or false");
        assert_eq!(kind(&json!({"type": "number"})), "number");
        assert_eq!(
            kind(&json!({"type": "integer", "minimum": 1})),
            "whole number, at least 1"
        );
        assert_eq!(kind(&json!({})), "value");
        assert_eq!(first_sentence("One. Two."), "One.");
        assert_eq!(first_sentence("No stop"), "No stop");
        assert!(first_sentence(&"word ".repeat(50)).ends_with("..."));
    }
}
