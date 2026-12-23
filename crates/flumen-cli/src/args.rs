//! Turns the words after a tool's name into its JSON arguments, by the
//! tool's own input schema from `tools/list`. Nothing here knows any tool:
//! every rule reads the schema.

use serde_json::{Map, Number, Value};

/// Where `name=@file` reads from: a path on this PC, or `-` for stdin.
pub trait Files {
    fn read_text(&mut self, source: &str) -> Result<String, String>;

    /// The call these files were read for is done: a file named
    /// `.flumen-<anything>` that the skill had the app write for it goes.
    fn finished(&mut self) {}
}

/// A file the app wrote only to pass its text to one call, named as the
/// skill tells apps to: `.flumen-<letters and digits>.md` or `.json`. Only
/// the name; the caller checks the file is in the shell's folder.
pub fn is_handoff_file(source: &str) -> bool {
    let Some(name) = std::path::Path::new(source)
        .file_name()
        .and_then(|name| name.to_str())
    else {
        return false;
    };
    let Some(rest) = name.strip_prefix(".flumen-") else {
        return false;
    };
    let Some((random, ext)) = rest.rsplit_once('.') else {
        return false;
    };
    !random.is_empty()
        && random.chars().all(|c| c.is_ascii_alphanumeric())
        && (ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("json"))
}

/// A tool's argument names as the schema lists them.
pub fn properties(tool: &Value) -> Option<&Map<String, Value>> {
    tool.get("inputSchema")?.get("properties")?.as_object()
}

/// The argument that can be given without its name: the first one the
/// schema requires.
pub fn first_required(tool: &Value) -> Option<&str> {
    tool.get("inputSchema")?
        .get("required")?
        .as_array()?
        .first()?
        .as_str()
}

/// `-` and `_` are the same, and case doesn't matter.
pub fn same_name(typed: &str, listed: &str) -> bool {
    let norm = |s: &str| s.replace('-', "_").to_lowercase();
    typed == listed || norm(typed) == norm(listed)
}

/// Builds the `arguments` object for a call to `tool` from the words typed
/// after its name.
pub fn build(tool: &Value, words: &[String], files: &mut dyn Files) -> Result<Value, String> {
    let empty = Map::new();
    let props = properties(tool).unwrap_or(&empty);
    let first = first_required(tool);
    let mut out = Map::new();
    // The argument the word before set from text typed inline, and that
    // text, so a word the shell split off an unquoted value joins it again.
    let mut last_inline: Option<(&str, String)> = None;
    for word in words {
        let (name, raw) = match keyed(word) {
            Some((key, value)) => match props
                .get_key_value(key)
                .map(|(name, _)| name)
                .or_else(|| props.keys().find(|p| same_name(key, p)))
            {
                Some(name) => (name.as_str(), value),
                None => return Err(unknown_argument(tool, key, props, first)),
            },
            None => match first {
                Some(name) if !out.contains_key(name) => (name, word.as_str()),
                // `note=Plans/Sync plan` reaches here as two words: the
                // value was meant whole, so it is read whole.
                _ if last_inline.is_some() => {
                    let (prev, typed) = last_inline.take().unwrap_or_default();
                    let whole = format!("{typed} {word}");
                    let schema = props.get(prev).unwrap_or(&Value::Null);
                    out.insert(prev.to_owned(), value_for(prev, schema, &whole, files)?);
                    last_inline = Some((prev, whole));
                    continue;
                }
                Some(name) => {
                    return Err(format!(
                        "only {name} can be given without its name, and it is already given; name the others, like name=value (\"{word}\")"
                    ));
                }
                None => {
                    return Err(format!(
                        "{} takes no value without a name; name it, like name=value (\"{word}\")",
                        tool_name(tool)
                    ));
                }
            },
        };
        if out.contains_key(name) {
            return Err(format!("{name} is given twice"));
        }
        let schema = props.get(name).unwrap_or(&Value::Null);
        let value = value_for(name, schema, raw, files)?;
        // Text, or a list typed as `a,b`: what the shell can split on spaces.
        let typed = !raw.starts_with('@') && !raw.trim_start().starts_with(['[', '{']);
        let splittable = value.is_string() || (value.is_array() && typed);
        last_inline = (splittable && typed).then(|| (name, raw.to_owned()));
        out.insert(name.to_owned(), value);
    }
    Ok(Value::Object(out))
}

fn tool_name(tool: &Value) -> &str {
    tool.get("name")
        .and_then(Value::as_str)
        .unwrap_or("this tool")
}

/// `name=value`, when the part before `=` looks like an argument name.
fn keyed(word: &str) -> Option<(&str, &str)> {
    let (key, value) = word.split_once('=')?;
    let looks_like_name = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    looks_like_name.then_some((key, value))
}

fn unknown_argument(
    tool: &Value,
    key: &str,
    props: &Map<String, Value>,
    first: Option<&str>,
) -> String {
    let names: Vec<&str> = props.keys().map(String::as_str).collect();
    let mut msg = format!("{} has no argument \"{key}\"", tool_name(tool));
    if names.is_empty() {
        msg.push_str(" and takes none");
    } else {
        msg.push_str(&format!("; its arguments are {}", names.join(", ")));
    }
    if let Some(first) = first {
        msg.push_str(&format!(
            ". For a value with \"=\" in it, name it: {first}=\"{key}=...\""
        ));
    }
    msg
}

/// The schema's types, `null` last: `"string"` or `["string", "null"]`.
fn types(schema: &Value) -> Vec<&str> {
    match schema.get("type") {
        Some(Value::String(t)) => vec![t.as_str()],
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

/// Whether `@source` names a file to read: stdin (`-`), or a name with a
/// dot or a path separator, as `plan.md` or `./notes`. A bare word, as in
/// `@alice`, is text, even when a file of that name is there.
fn names_a_file(source: &str) -> bool {
    source.is_empty() || source == "-" || source.contains(['.', '/', '\\'])
}

/// One value by its schema: text as is, numbers and `true`/`false`
/// parsed, a list as `a,b,c` or JSON, an object as JSON. `@file` reads the
/// file (`@-` reads stdin), and `@@` starts a value with a plain `@`.
pub fn value_for(
    name: &str,
    schema: &Value,
    raw: &str,
    files: &mut dyn Files,
) -> Result<Value, String> {
    let (text, from_file) = if let Some(rest) = raw.strip_prefix("@@") {
        (format!("@{rest}"), false)
    } else if let Some(source) = raw.strip_prefix('@').filter(|s| names_a_file(s)) {
        if source.is_empty() {
            return Err(format!(
                "{name}=@ needs a file after the @ (or @- for stdin, or @@ for a value that starts with @)"
            ));
        }
        if cfg!(windows) && driveless_root(source) {
            return Err(format!(
                "{name}=@{source} has no drive, so it can mean another folder to your app's file tool than to this shell (/tmp is one); give a path in the current folder, like @plan.md, or a full Windows path, like @C:\\Users\\me\\plan.md"
            ));
        }
        let text = files
            .read_text(source)
            .map_err(|e| format!("{name}: {e}. For a value that starts with @, write @@"))?;
        (text, true)
    } else {
        (raw.to_owned(), false)
    };
    let kinds = types(schema);
    let looks_json = matches!(text.trim_start().chars().next(), Some('[' | '{'));
    // A value that may be text or a list is the list when it is JSON list
    // text, as `note='["A/One","B/Two"]'`; `[Draft] plan` stays text.
    if kinds.contains(&"array")
        && kinds.contains(&"string")
        && text.trim_start().starts_with('[')
        && let Ok(list @ Value::Array(_)) = serde_json::from_str::<Value>(text.trim())
    {
        return Ok(list);
    }
    if kinds.contains(&"object") && kinds.contains(&"string") && text.trim_start().starts_with('{')
    {
        return json_of(name, &text, "object", Value::is_object);
    }
    let text = match kinds.iter().find(|k| **k != "null") {
        Some(&"string") if !from_file => inline_text(&text),
        None if !from_file && !looks_json => inline_text(&text),
        _ => text,
    };
    if kinds.contains(&"null") && !from_file && text == "null" {
        return Ok(Value::Null);
    }
    let kind = kinds.iter().copied().find(|k| *k != "null");
    match kind {
        Some("string") => Ok(Value::String(text)),
        Some("integer") => integer(name, &text),
        Some("number") => number(name, &text),
        Some("boolean") => boolean(name, &text),
        Some("array") => {
            if from_file || text.trim_start().starts_with('[') {
                return json_of(name, &text, "list", Value::is_array);
            }
            let item = schema.get("items").unwrap_or(&Value::Null);
            let item_kind = types(item).into_iter().find(|k| *k != "null");
            if matches!(item_kind, Some("object") | Some("array")) {
                return Err(format!(
                    "{name} is a list of objects, so give it as JSON: {name}='[{{...}}]' or {name}=@file.json"
                ));
            }
            let items = list_items(&text)
                .into_iter()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|part| match item_kind {
                    Some("integer") => integer(name, part),
                    Some("number") => number(name, part),
                    Some("boolean") => boolean(name, part),
                    _ => Ok(Value::String(part.to_owned())),
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Value::Array(items))
        }
        Some("object") => {
            if !from_file && !text.trim_start().starts_with('{') {
                return Err(format!(
                    "{name} is an object, so give it as JSON: {name}='{{...}}' or {name}=@file.json"
                ));
            }
            json_of(name, &text, "object", Value::is_object)
        }
        // No type, or one this command doesn't know: JSON when it looks
        // like JSON, else the text.
        _ => {
            let trimmed = text.trim_start();
            if trimmed.starts_with('[') || trimmed.starts_with('{') {
                json_of(name, &text, "JSON value", |_| true)
            } else {
                Ok(Value::String(text))
            }
        }
    }
}

/// Text typed on the command line, which is one line: `\n` in it is a
/// line break, as an app writes it inline, and `\t` and `\"` are a tab and
/// a quote, and a backslash before other punctuation (`\&`) is kept as a
/// Markdown escape. Left exactly as typed when it holds no `\n`, `\\`, a
/// backslash before a letter or digit (`\d`), or a drive path anywhere
/// (`C:\temp\notes.txt`), so a path or a pattern is never changed.
fn inline_text(text: &str) -> String {
    let drive_path = text
        .as_bytes()
        .windows(3)
        .any(|w| w[0].is_ascii_alphabetic() && w[1] == b':' && w[2] == b'\\');
    if !text.contains("\\n") || drive_path {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('"') => out.push('"'),
            // A Markdown escape, as `\&` or `\_`, stays for the page to
            // read; `\\` means the backslash itself, so nothing is changed.
            Some(next) if next.is_ascii_punctuation() && next != '\\' => {
                out.push('\\');
                out.push(next);
            }
            _ => return text.to_owned(),
        }
    }
    out
}

/// The items of a list typed as `a,b,c`. When the text has both commas
/// with a space after them and commas without, and the bare ones part it
/// into words with spaces, only those part items, so prose keeps its
/// commas: `Which DB, if any?,How to sync` is two items, `a,b, c` three.
fn list_items(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let spaced = |i: usize| bytes.get(i + 1).is_some_and(u8::is_ascii_whitespace);
    let commas: Vec<usize> = text.match_indices(',').map(|(i, _)| i).collect();
    let parts = |cut: &dyn Fn(usize) -> bool| {
        let mut items = vec![];
        let mut start = 0;
        for &i in &commas {
            if cut(i) {
                items.push(&text[start..i]);
                start = i + 1;
            }
        }
        items.push(&text[start..]);
        items
    };
    let every = parts(&|_| true);
    if !commas.iter().any(|&i| spaced(i)) {
        return every;
    }
    let bare = parts(&|i| !spaced(i));
    let filled: Vec<&str> = bare
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect();
    let prose = filled.len() > 1 && filled.iter().all(|part| part.contains(char::is_whitespace));
    match prose {
        true => bare,
        false => every,
    }
}

/// A path from the root of no named drive, like `/tmp/plan.md` or
/// `\tmp\plan.md`. On Windows, Git Bash reads `/tmp` as the temp folder
/// while an app's file tool reads it as `C:\tmp`, so the two can see
/// different files. A network path (`\\server\share`) names its place.
fn driveless_root(source: &str) -> bool {
    let mut chars = source.chars();
    let slash = |c: Option<char>| matches!(c, Some('/' | '\\'));
    slash(chars.next()) && !slash(chars.next())
}

fn integer(name: &str, text: &str) -> Result<Value, String> {
    text.trim()
        .parse::<i64>()
        .map(Value::from)
        .map_err(|_| format!("{name} needs a whole number, not \"{text}\""))
}

fn number(name: &str, text: &str) -> Result<Value, String> {
    let t = text.trim();
    if let Ok(whole) = t.parse::<i64>() {
        return Ok(Value::from(whole));
    }
    t.parse::<f64>()
        .ok()
        .and_then(Number::from_f64)
        .map(Value::Number)
        .ok_or_else(|| format!("{name} needs a number, not \"{text}\""))
}

fn boolean(name: &str, text: &str) -> Result<Value, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(Value::Bool(true)),
        "false" => Ok(Value::Bool(false)),
        _ => Err(format!("{name} needs true or false, not \"{text}\"")),
    }
}

fn json_of(name: &str, text: &str, what: &str, ok: fn(&Value) -> bool) -> Result<Value, String> {
    let value: Value =
        serde_json::from_str(text.trim()).map_err(|e| format!("{name} isn't valid JSON: {e}"))?;
    if ok(&value) {
        Ok(value)
    } else {
        Err(format!("{name} needs a JSON {what}"))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    /// Files a test hands out by name.
    #[derive(Default)]
    pub struct FakeFiles(pub HashMap<String, String>);

    impl Files for FakeFiles {
        fn read_text(&mut self, source: &str) -> Result<String, String> {
            self.0
                .get(source)
                .cloned()
                .ok_or_else(|| format!("can't read {source}"))
        }
    }

    /// Today's `tools/list`, as Flumen sent it to this command with every
    /// access switch on (captured from a release build on 2026-11-26).
    pub fn todays_tools() -> Vec<Value> {
        let list: Value = serde_json::from_str(include_str!("../tests/tools-list.json")).unwrap();
        list["tools"].as_array().unwrap().clone()
    }

    pub fn tool(name: &str) -> Value {
        todays_tools()
            .into_iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("no tool {name} in the fixture"))
    }

    fn build_words(tool: &Value, words: &[&str]) -> Result<Value, String> {
        let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        build(tool, &words, &mut FakeFiles::default())
    }

    #[test]
    fn reminders_take_offsets_as_json_and_clock_times_as_text() {
        let list: Value = serde_json::from_str(include_str!("../tests/tools-full.json")).unwrap();
        for name in ["create_task", "update_task"] {
            let tool = list["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == name)
                .unwrap();
            let title = if name == "create_task" {
                "title=Kahve"
            } else {
                "task=Kahve"
            };
            let args = build_words(
                tool,
                &[title, r#"reminder={"offset_days":-1,"time":"10:00"}"#],
            )
            .unwrap();
            assert_eq!(args["reminder"]["offset_days"], -1);
            let args = build_words(tool, &[title, "reminder=10:00"]).unwrap();
            assert_eq!(args["reminder"], "10:00");
        }
    }

    #[test]
    fn a_tasks_notes_are_a_comma_list_or_json() {
        let list: Value = serde_json::from_str(include_str!("../tests/tools-full.json")).unwrap();
        for (name, first, key) in [
            ("create_task", "title", "notes"),
            ("update_task", "task", "add_notes"),
            ("update_task", "task", "remove_notes"),
        ] {
            let tools = list["tools"].as_array().unwrap();
            let tool = tools.iter().find(|t| t["name"] == name).unwrap();
            let notes = |raw: &str| {
                let args = build_words(tool, &[&format!("{first}=Kahve"), &format!("{key}={raw}")]);
                args.unwrap()[key].clone()
            };
            assert_eq!(notes("Plans/Video post"), json!(["Plans/Video post"]));
            assert_eq!(
                notes("Plans/Video,Roadmap"),
                json!(["Plans/Video", "Roadmap"])
            );
            assert_eq!(notes(r#"["Milk, eggs"]"#), json!(["Milk, eggs"]));
        }
    }

    #[test]
    fn the_first_required_argument_needs_no_name() {
        let search = tool("search_ai_notes");
        assert_eq!(
            build_words(&search, &["pdf export"]).unwrap(),
            json!({ "query": "pdf export" })
        );
        assert_eq!(
            build_words(&search, &["query=pdf export"]).unwrap(),
            json!({ "query": "pdf export" }),
            "and works with its name too"
        );
        assert_eq!(
            build_words(&search, &["a", "b"]).unwrap(),
            json!({ "query": "a b" }),
            "words the shell split are one value"
        );
        assert!(
            build_words(&search, &["a", "query=b"]).is_err(),
            "given twice"
        );
        let tags = tool("list_ai_tags");
        assert!(build_words(&tags, &["x"]).is_err(), "no required argument");
    }

    #[test]
    fn values_follow_the_schema_types() {
        let search = tool("search_ai_notes");
        assert_eq!(
            build_words(
                &search,
                &["q", "limit=5", "tags=plan, flumen-app,", "in-trash=TRUE"]
            )
            .unwrap(),
            json!({ "query": "q", "limit": 5, "tags": ["plan", "flumen-app"], "in_trash": true })
        );
        assert_eq!(
            build_words(&search, &["q", r#"tags=["a,b"]"#]).unwrap()["tags"],
            json!(["a,b"]),
            "JSON keeps a comma inside a tag"
        );
        assert_eq!(
            build_words(&search, &["q", "tags="]).unwrap()["tags"],
            json!([])
        );
        // Prose items keep their commas when bare commas part them.
        assert_eq!(
            build_words(
                &search,
                &[
                    "q",
                    "tags=Which DB, if any?,How to sync,Keep notes, or not?"
                ]
            )
            .unwrap()["tags"],
            json!(["Which DB, if any?", "How to sync", "Keep notes, or not?"])
        );
        assert_eq!(
            build_words(&search, &["q", "tags=a,b, c"]).unwrap()["tags"],
            json!(["a", "b", "c"]),
            "words, not prose: every comma parts"
        );
        assert_eq!(
            build_words(&search, &["q", "tags=a,b,"]).unwrap()["tags"],
            json!(["a", "b"]),
            "a comma at the end parts nothing"
        );
        assert_eq!(
            build_words(&search, &["q", "tags=Ship it, then rest, "]).unwrap()["tags"],
            json!(["Ship it", "then rest"]),
            "only spaced commas: every comma parts"
        );
        assert!(build_words(&search, &["q", "limit=five"]).is_err());
        assert!(
            build_words(&search, &["q", "limit=2.5"]).is_err(),
            "integer"
        );
        assert!(build_words(&search, &["q", "in_trash=yes"]).is_err());
        // Text stays text, even when it looks like JSON or a number.
        assert_eq!(
            build_words(&search, &["[1, 2]"]).unwrap(),
            json!({ "query": "[1, 2]" })
        );
        assert_eq!(
            build_words(&search, &["42"]).unwrap(),
            json!({ "query": "42" })
        );
    }

    #[test]
    fn objects_and_lists_of_objects_take_json() {
        let read_image = tool("read_image");
        let args = build_words(
            &read_image,
            &[
                "n1",
                "image=abc",
                r#"crop={"x":1,"y":2,"width":3,"height":4}"#,
            ],
        )
        .unwrap();
        assert_eq!(args["crop"]["width"], 3);
        assert!(build_words(&read_image, &["n1", "crop=1,2,3,4"]).is_err());
        assert!(build_words(&read_image, &["n1", "crop={oops"]).is_err());
        assert!(
            build_words(&read_image, &["n1", "crop=[1]"]).is_err(),
            "an object"
        );

        let cards = tool("add_flashcards");
        let array_field = properties(&cards)
            .unwrap()
            .iter()
            .find(|(_, s)| s["type"] == "array" && s["items"]["type"] == "object")
            .map(|(name, _)| name.clone())
            .expect("a list of objects");
        let ok = build_words(
            &cards,
            &[
                "n1",
                &format!(r#"{array_field}=[{{"question":"Q","answer":"A"}}]"#),
            ],
        )
        .unwrap();
        assert_eq!(ok[&array_field][0]["question"], "Q");
        assert!(build_words(&cards, &["n1", &format!("{array_field}=Q,A")]).is_err());
    }

    #[test]
    fn numbers_and_nullable_text() {
        let schema = json!({ "type": "number" });
        let mut files = FakeFiles::default();
        assert_eq!(
            value_for("x", &schema, "100", &mut files).unwrap(),
            json!(100)
        );
        assert_eq!(
            value_for("x", &schema, "-2.5", &mut files).unwrap(),
            json!(-2.5)
        );
        assert!(value_for("x", &schema, "NaN", &mut files).is_err());
        let nullable = json!({ "type": ["string", "null"] });
        assert_eq!(
            value_for("a", &nullable, "null", &mut files).unwrap(),
            Value::Null
        );
        assert_eq!(
            value_for("a", &nullable, "nul", &mut files).unwrap(),
            json!("nul")
        );
        let plain = json!({ "type": "string" });
        assert_eq!(
            value_for("a", &plain, "null", &mut files).unwrap(),
            json!("null")
        );
        let untyped = json!({});
        assert_eq!(
            value_for("a", &untyped, r#"{"k":1}"#, &mut files).unwrap(),
            json!({"k": 1})
        );
        assert_eq!(
            value_for("a", &untyped, "text", &mut files).unwrap(),
            json!("text")
        );
    }

    #[test]
    fn at_file_reads_text_or_json_by_type() {
        let mut files = FakeFiles::default();
        files
            .0
            .insert("plan.md".into(), "# Plan\n\n- [ ] Step".into());
        files.0.insert(
            "crop.json".into(),
            r#" {"x":0,"y":0,"width":9,"height":9} "#.into(),
        );
        files.0.insert("tags.json".into(), r#"["a", "b"]"#.into());
        files.0.insert("-".into(), "from stdin".into());
        let text = json!({ "type": "string" });
        let object = json!({ "type": "object" });
        let list = json!({ "type": "array", "items": { "type": "string" } });
        assert_eq!(
            value_for("markdown", &text, "@plan.md", &mut files).unwrap(),
            json!("# Plan\n\n- [ ] Step")
        );
        assert_eq!(
            value_for("crop", &object, "@crop.json", &mut files).unwrap()["width"],
            9
        );
        assert_eq!(
            value_for("tags", &list, "@tags.json", &mut files).unwrap(),
            json!(["a", "b"])
        );
        assert_eq!(
            value_for("q", &text, "@-", &mut files).unwrap(),
            json!("from stdin")
        );
        assert_eq!(
            value_for("q", &text, "@@user", &mut files).unwrap(),
            json!("@user")
        );
        let missing = value_for("q", &text, "@nope.md", &mut files).unwrap_err();
        assert!(missing.contains("@@"), "{missing}");
        // A bare @word is text, never a file of that name.
        assert_eq!(
            value_for("q", &text, "@alice", &mut files).unwrap(),
            json!("@alice")
        );
        assert!(value_for("q", &text, "@", &mut files).is_err());
        assert!(
            value_for("tags", &list, "@plan.md", &mut files).is_err(),
            "not JSON"
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_at_path_with_no_drive_is_refused() {
        let mut files = FakeFiles::default();
        for path in ["/tmp/plan.md", r"\tmp\plan.md"] {
            files
                .0
                .insert(path.into(), "an older session's text".into());
        }
        files.0.insert(r"C:\tmp\plan.md".into(), "# Plan".into());
        files.0.insert("plan.md".into(), "# Plan".into());
        files
            .0
            .insert(r"\\server\share\plan.md".into(), "# Plan".into());
        let text = json!({ "type": "string" });
        for path in ["/tmp/plan.md", r"\tmp\plan.md"] {
            let msg = value_for("markdown", &text, &format!("@{path}"), &mut files).unwrap_err();
            assert!(
                msg.contains("has no drive")
                    && msg.contains("in the current folder")
                    && msg.contains("full Windows path"),
                "{msg}"
            );
        }
        for path in [r"C:\tmp\plan.md", "plan.md", r"\\server\share\plan.md"] {
            assert_eq!(
                value_for("markdown", &text, &format!("@{path}"), &mut files).unwrap(),
                json!("# Plan"),
                "{path}"
            );
        }
    }

    #[test]
    fn inline_text_takes_line_breaks_and_leaves_paths_and_files_alone() {
        let mut files = FakeFiles::default();
        files.0.insert("plan.md".into(), r"a\nb".into());
        let text = json!({ "type": "string" });
        let untyped = json!({});
        let cases = [
            (
                r"## Goal\nKeep it.\n\n- [ ] Step",
                "## Goal\nKeep it.\n\n- [ ] Step",
            ),
            (r"a\tb\nc", "a\tb\nc"),
            (r#"say \"hi\"\nthen"#, "say \"hi\"\nthen"),
            // No `\n`: as typed, a tab or a quote too.
            (r"a\tb", r"a\tb"),
            (r"Work\temp", r"Work\temp"),
            // Any other backslash, `\\` too, or a drive path anywhere.
            (r"literal \\n here", r"literal \\n here"),
            (r"C:\Users\me\new.md", r"C:\Users\me\new.md"),
            (r"C:\new", r"C:\new"),
            (r"saved in C:\temp\notes.txt", r"saved in C:\temp\notes.txt"),
            (r"see D:\tools\new", r"see D:\tools\new"),
            (r"\\server\new", r"\\server\new"),
            (r"see \\nas\new", r"see \\nas\new"),
            (r"match \d+\n", r"match \d+\n"),
            // A Markdown escape doesn't stop the line breaks.
            (
                r"?? Why x: \&'a str?\nIt borrows.\n\n?? Next",
                "?? Why x: \\&'a str?\nIt borrows.\n\n?? Next",
            ),
            (r"parse\_args\nnext", "parse\\_args\nnext"),
            (r"ends with \n\", r"ends with \n\"),
            ("plain", "plain"),
        ];
        for (typed, meant) in cases {
            assert_eq!(
                value_for("markdown", &text, typed, &mut files).unwrap(),
                json!(meant),
                "{typed}"
            );
            assert_eq!(
                value_for("x", &untyped, typed, &mut files).unwrap(),
                json!(meant),
                "untyped {typed}"
            );
        }
        assert_eq!(
            value_for("markdown", &text, "@plan.md", &mut files).unwrap(),
            json!(r"a\nb"),
            "a file's text is as written"
        );
        assert_eq!(
            value_for("x", &untyped, r#"{"a":"b\nc"}"#, &mut files).unwrap(),
            json!({ "a": "b\nc" }),
            "JSON keeps its own escapes"
        );
        let list = json!({ "type": "array", "items": { "type": "string" } });
        assert_eq!(
            value_for("tags", &list, r"a\nb", &mut files).unwrap(),
            json!([r"a\nb"])
        );
    }

    #[test]
    fn a_value_the_shell_split_is_read_whole() {
        let read = tool("read_note");
        assert_eq!(
            build_words(&read, &["note_id=Plans/Offline", "sync", "plan"]).unwrap(),
            json!({ "note_id": "Plans/Offline sync plan" })
        );
        let search = tool("search_ai_notes");
        assert_eq!(
            build_words(&search, &["pdf", "export", "limit=3"]).unwrap(),
            json!({ "query": "pdf export", "limit": 3 })
        );
        // A list typed as a,b: the words go back into the item they left.
        assert_eq!(
            build_words(&search, &["q", "tags=one,regex", "crate,two"]).unwrap()["tags"],
            json!(["one", "regex crate", "two"])
        );
        let err = build_words(&search, &["q", "limit=3", "x"]).unwrap_err();
        assert!(
            err.contains("only query can be given without its name"),
            "a number isn't text the shell split: {err}"
        );
    }

    #[test]
    fn dashes_underscores_and_unknown_names() {
        let read = tool("read_note");
        let args = build_words(
            &read,
            &["note-id=abc", "include-blocks=true", "MAX_BLOCKS=3"],
        )
        .unwrap();
        assert_eq!(
            args,
            json!({ "note_id": "abc", "include_blocks": true, "max_blocks": 3 })
        );
        let err = build_words(&read, &["nope=1"]).unwrap_err();
        assert!(
            err.contains("no argument \"nope\"") && err.contains("note_id"),
            "{err}"
        );
        // Text with `=` that isn't a name goes to the first argument.
        let search = tool("search_ai_notes");
        assert_eq!(
            build_words(&search, &["a + b = c"]).unwrap(),
            json!({ "query": "a + b = c" })
        );
        assert_eq!(
            build_words(&search, &["query=x=y"]).unwrap(),
            json!({ "query": "x=y" })
        );
    }

    #[test]
    fn every_listed_tool_takes_its_first_required_argument_unnamed() {
        for tool in todays_tools() {
            let Some(first) = first_required(&tool) else {
                continue;
            };
            let schema = &properties(&tool).unwrap()[first];
            if schema["type"] != "string" {
                continue;
            }
            let args = build_words(&tool, &["value"]).unwrap();
            assert_eq!(args[first], "value", "{}", tool["name"]);
        }
    }

    #[test]
    fn a_value_that_may_be_a_list_is_one_when_it_is_json_list_text() {
        let read = json!({
            "name": "read",
            "inputSchema": {
                "type": "object",
                "properties": { "note": { "type": ["string", "array"], "items": { "type": "string" } } },
                "required": ["note"]
            }
        });
        assert_eq!(
            build_words(&read, &[r#"note=["A/One","B/Two"]"#]).unwrap(),
            json!({ "note": ["A/One", "B/Two"] })
        );
        assert_eq!(
            build_words(&read, &[r#"["A/One", "B/Two"]"#]).unwrap(),
            json!({ "note": ["A/One", "B/Two"] }),
            "unnamed too"
        );
        // Text that only starts with a bracket stays text.
        assert_eq!(
            build_words(&read, &["note=[Draft] plan"]).unwrap(),
            json!({ "note": "[Draft] plan" })
        );
        assert_eq!(
            build_words(&read, &["note=Plans/Sync plan"]).unwrap(),
            json!({ "note": "Plans/Sync plan" })
        );
    }
}

#[cfg(test)]
mod confirm_tests {
    use super::*;
    use serde_json::json;

    fn full(name: &str) -> Value {
        let list: Value = serde_json::from_str(include_str!("../tests/tools-full.json")).unwrap();
        list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .cloned()
            .unwrap()
    }

    struct NoFiles;

    impl Files for NoFiles {
        fn read_text(&mut self, source: &str) -> Result<String, String> {
            Err(format!("can't read {source}"))
        }
    }

    #[test]
    fn the_command_passes_a_confirm_token_on_a_write() {
        let words: Vec<String> = [
            "note=Preferences/Index",
            "append=- Keep it short.",
            "confirm=0123abcd",
        ]
        .iter()
        .map(|w| w.to_string())
        .collect();
        let args = build(&full("edit_page"), &words, &mut NoFiles).unwrap();
        assert_eq!(args["confirm"], json!("0123abcd"));
        assert_eq!(args["note"], json!("Preferences/Index"));
        // A read takes none.
        let words = vec!["note=Preferences/Index".to_owned(), "confirm=x".to_owned()];
        assert!(build(&full("read"), &words, &mut NoFiles).is_err());
    }
}
