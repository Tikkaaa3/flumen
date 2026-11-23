//! Checks a tool call's arguments against the tool's own `inputSchema`
//! before it runs, so a call with a stray field, a wrong type, or a value
//! out of range fails with a message naming where, what, and the fix,
//! instead of being half ignored.
//!
//! It covers the JSON Schema subset the tool schemas use: `type` (one or a
//! union), `required`, `enum`, `properties` (closed: an unknown field is an
//! error), `items`, `minItems`/`maxItems`, and `minimum`/`maximum`.

use serde_json::{Map, Value};

/// Checks `args` against `schema`, the input schema of the tool `tool`.
pub fn check_args(tool: &str, schema: &Value, args: &Value) -> Result<(), String> {
    check(schema, args, &Path::Root(tool))
}

/// Where a value sits: the call itself, or a field path inside it.
enum Path<'a> {
    Root(&'a str),
    At(String),
}

impl Path<'_> {
    /// The path of field `key` under this one.
    fn field(&self, key: &str) -> Path<'static> {
        match self {
            Path::Root(_) => Path::At(key.to_owned()),
            Path::At(path) => Path::At(format!("{path}.{key}")),
        }
    }

    fn item(&self, ix: usize) -> Path<'static> {
        match self {
            Path::Root(_) => Path::At(format!("[{ix}]")),
            Path::At(path) => Path::At(format!("{path}[{ix}]")),
        }
    }

    /// How a message names it as a value: `tags`, `operations[2].kind`.
    fn value(&self) -> String {
        match self {
            Path::Root(tool) => format!("the arguments to {tool}"),
            Path::At(path) => path.clone(),
        }
    }

    /// How a message names it as a place fields sit in: `update_note`,
    /// `canvas_ops.add_nodes[0]`.
    fn place(&self) -> String {
        match self {
            Path::Root(tool) => (*tool).to_owned(),
            Path::At(path) => path.clone(),
        }
    }
}

fn check(schema: &Value, value: &Value, path: &Path<'_>) -> Result<(), String> {
    if let Some(types) = schema.get("type") {
        let allowed: Vec<&str> = match types {
            Value::String(one) => vec![one.as_str()],
            Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        if !allowed.is_empty() && !allowed.iter().any(|ty| is_type(value, ty)) {
            return Err(type_error(schema, &allowed, value, path));
        }
    }
    if let Some(Value::Array(options)) = schema.get("enum")
        && !value.is_null()
        && !options.contains(value)
    {
        let names: Vec<String> = options.iter().map(show).collect();
        let mut msg = format!(
            "{} must be one of: {}; got {}",
            path.value(),
            names.join(", "),
            show(value)
        );
        if let Some(got) = value.as_str() {
            let options = || options.iter().filter_map(Value::as_str);
            // A near miss is never steered to an option that takes things
            // away: "rename_block" isn't one letter from meaning remove.
            let near = nearest(got, options().filter(|option| !destructive(option)))
                .or_else(|| changing(got, options()));
            if let Some(near) = near {
                msg.push_str(&format!("; did you mean {near:?}?"));
                msg.push_str(aside(got, near));
            }
        }
        return Err(msg);
    }
    if let Some(n) = value.as_f64() {
        if let Some(min) = schema.get("minimum").and_then(Value::as_f64)
            && n < min
        {
            return Err(format!(
                "{} must be at least {}, got {}",
                path.value(),
                show_num(min),
                value
            ));
        }
        if let Some(max) = schema.get("maximum").and_then(Value::as_f64)
            && n > max
        {
            return Err(format!(
                "{} must be at most {}, got {}",
                path.value(),
                show_num(max),
                value
            ));
        }
    }
    match value {
        Value::Object(map) => check_object(schema, map, path),
        Value::Array(items) => {
            let count = items.len() as u64;
            if let Some(min) = schema.get("minItems").and_then(Value::as_u64)
                && count < min
            {
                return Err(format!(
                    "{} needs at least {min} {}, got {count}",
                    path.value(),
                    if min == 1 { "item" } else { "items" }
                ));
            }
            if let Some(max) = schema.get("maxItems").and_then(Value::as_u64)
                && count > max
            {
                return Err(format!(
                    "{} takes at most {max} {}, got {count}",
                    path.value(),
                    if max == 1 { "item" } else { "items" }
                ));
            }
            if let Some(item_schema) = schema.get("items") {
                for (ix, item) in items.iter().enumerate() {
                    check(item_schema, item, &path.item(ix))?;
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn check_object(schema: &Value, map: &Map<String, Value>, path: &Path<'_>) -> Result<(), String> {
    let properties = schema.get("properties").and_then(Value::as_object);
    // A misspelt field reads better as "did you mean" than as a missing one.
    if let Some(properties) = properties {
        check_known(map, properties, path)?;
    }
    if let Some(Value::Array(required)) = schema.get("required") {
        for key in required.iter().filter_map(Value::as_str) {
            if map.get(key).is_none_or(Value::is_null) {
                return Err(format!(
                    "missing required field {key:?} in {}",
                    path.place()
                ));
            }
        }
    }
    let Some(properties) = properties else {
        return Ok(());
    };
    for (key, value) in map {
        check(&properties[key], value, &path.field(key))?;
    }
    Ok(())
}

fn check_known(
    map: &Map<String, Value>,
    properties: &Map<String, Value>,
    path: &Path<'_>,
) -> Result<(), String> {
    for key in map.keys() {
        if !properties.contains_key(key) {
            let mut msg = format!("unknown field {key:?} in {}", path.place());
            let fields = || properties.keys().map(String::as_str);
            // As with ops, a near miss never points at a field that takes
            // things away: "move_nodes" isn't a typo of "remove_nodes".
            let near = nearest(key, fields().filter(|field| !destructive(field)))
                .or_else(|| changing(key, fields()));
            match near {
                Some(near) => {
                    msg.push_str(&format!("; did you mean {near:?}?"));
                    msg.push_str(aside(key, near));
                }
                None if properties.is_empty() => msg.push_str("; it takes no fields"),
                None => {
                    let known: Vec<&str> = properties.keys().map(String::as_str).collect();
                    msg.push_str(&format!("; known fields: {}", known.join(", ")));
                }
            }
            return Err(msg);
        }
    }
    Ok(())
}

fn is_type(value: &Value, ty: &str) -> bool {
    match ty {
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => {
            value.is_i64()
                || value.is_u64()
                || value
                    .as_f64()
                    .is_some_and(|n| n.fract() == 0.0 && n.abs() < 9e15)
        }
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn type_error(schema: &Value, allowed: &[&str], value: &Value, path: &Path<'_>) -> String {
    let wanted: Vec<String> = allowed
        .iter()
        .map(|ty| match *ty {
            "array" => match schema.pointer("/items/type").and_then(Value::as_str) {
                Some(item) => format!("an array of {}", plural(item)),
                None => "an array".to_owned(),
            },
            other => a_type(other).to_owned(),
        })
        .collect();
    let mut msg = format!(
        "{} must be {}, got {}",
        path.value(),
        wanted.join(" or "),
        a_value(value)
    );
    // The fix, when it is plain: wrap one value in a list, unquote a number.
    if allowed.contains(&"array") && !value.is_array() && !value.is_null() {
        msg.push_str(&format!("; use [{value}]"));
    } else if let Some(raw) = value.as_str()
        && (allowed.contains(&"number") || allowed.contains(&"integer"))
        && raw.trim().parse::<f64>().is_ok()
    {
        msg.push_str(&format!("; send the number without quotes: {}", raw.trim()));
    } else if let Some(raw) = value.as_str()
        && allowed.contains(&"boolean")
        && matches!(raw, "true" | "false")
    {
        msg.push_str(&format!("; send {raw} without quotes"));
    }
    msg
}

fn a_type(ty: &str) -> &'static str {
    match ty {
        "string" => "a string",
        "number" => "a number",
        "integer" => "a whole number",
        "boolean" => "true or false",
        "array" => "an array",
        "object" => "an object",
        "null" => "null",
        _ => "a value",
    }
}

fn plural(ty: &str) -> &'static str {
    match ty {
        "string" => "strings",
        "number" => "numbers",
        "integer" => "whole numbers",
        "object" => "objects",
        _ => "values",
    }
}

fn a_value(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(n) if n.is_f64() && n.as_f64().is_some_and(|f| f.fract() != 0.0) => {
            "a fraction"
        }
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) => format!("{s:?}"),
        other => other.to_string(),
    }
}

fn show_num(n: f64) -> String {
    match n.fract() == 0.0 {
        true => format!("{}", n as i64),
        false => n.to_string(),
    }
}

/// Whether `option` takes something away, as `remove_block` does.
fn destructive(option: &str) -> bool {
    ["remove", "delete", "trash"]
        .iter()
        .any(|word| option.starts_with(word))
}

/// The `update_*` option among `options` for `got` when it is a word for
/// changing something: `move_nodes` gives `update_nodes`, `edit_block`
/// `update_block`. Without one for the same items, `update_block`.
fn changing<'a>(got: &str, options: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let got = got.to_ascii_lowercase();
    // Whole words, so "remove" isn't read as "move".
    let changes = got.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| {
        [
            "rename", "edit", "change", "modify", "set", "rewrite", "move", "patch", "update",
        ]
        .contains(&word)
    });
    if !changes {
        return None;
    }
    let updates: Vec<&str> = options
        .filter(|option| option.starts_with("update_"))
        .collect();
    let items = |name: &str| -> String {
        name.split_once('_')
            .map_or("", |(_, items)| items)
            .trim_end_matches('s')
            .to_owned()
    };
    let wanted = items(&got);
    updates
        .iter()
        .find(|option| !wanted.is_empty() && items(option) == wanted)
        .or_else(|| updates.iter().find(|option| **option == "update_block"))
        .copied()
}

/// What to add after a "did you mean" `near` for `got`: a move is a new x
/// and y for a node or a shape, but page blocks don't move.
fn aside(got: &str, near: &str) -> &'static str {
    let got = got.to_ascii_lowercase();
    let has = |word: &str| {
        got.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == word)
    };
    if has("rename") {
        " (to rename the note, set title)"
    } else if has("move") && matches!(near, "update_nodes" | "update_shapes") {
        " (give the item's id with its new x and y)"
    } else if has("move") && near == "update_block" {
        " (a block doesn't move: remove_block it, then insert_after where it should go)"
    } else {
        ""
    }
}

/// The option closest to `got` when it is a likely typo of it.
fn nearest<'a>(got: &str, options: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let lower = got.to_ascii_lowercase();
    options
        .map(|option| (edit_distance(&lower, &option.to_ascii_lowercase()), option))
        .filter(|(distance, option)| {
            *distance <= (option.len() / 3).clamp(1, 3) || option.eq_ignore_ascii_case(got)
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, option)| option)
}

/// The edit distance between two short strings, such as two UUIDs.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut last = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let here = row[j + 1];
            row[j + 1] = (last + usize::from(ca != cb)).min(row[j] + 1).min(here + 1);
            last = here;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Value {
        json!({
            "type": "object",
            "required": ["note_id"],
            "properties": {
                "note_id": { "type": "string" },
                "tags": { "type": "array", "items": { "type": "string" } },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
                "alt": { "type": ["string", "null"] },
                "point": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                "operations": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["op"],
                        "properties": {
                            "op": { "type": "string", "enum": ["append_markdown", "update_block", "remove_block"] },
                            "color": { "type": "string" },
                            "done": { "type": "boolean" }
                        }
                    }
                }
            }
        })
    }

    fn err(args: Value) -> String {
        check_args("update_note", &schema(), &args).unwrap_err()
    }

    #[test]
    fn good_arguments_pass() {
        let args = json!({
            "note_id": "x", "tags": ["a"], "limit": 5, "alt": null, "point": [1, 2.5],
            "operations": [{ "op": "update_block", "done": true }]
        });
        assert_eq!(check_args("update_note", &schema(), &args), Ok(()));
        assert!(
            check_args(
                "t",
                &json!({"type": "object", "properties": {}}),
                &json!({})
            )
            .is_ok()
        );
    }

    #[test]
    fn each_mistake_says_where_what_and_the_fix() {
        assert_eq!(
            err(json!({ "note_id": "x", "tags": "atlas" })),
            "tags must be an array of strings, got a string; use [\"atlas\"]"
        );
        assert_eq!(
            err(json!({ "note_id": 12345 })),
            "note_id must be a string, got a number"
        );
        assert_eq!(
            err(json!({})),
            "missing required field \"note_id\" in update_note"
        );
        assert_eq!(
            err(json!({ "note_idd": "x" })),
            "unknown field \"note_idd\" in update_note; did you mean \"note_id\"?"
        );
        assert_eq!(
            err(json!({ "note_id": "x", "archived": true })),
            "unknown field \"archived\" in update_note; known fields: note_id, tags, limit, alt, point, operations"
        );
        assert_eq!(
            err(
                json!({ "note_id": "x", "operations": [{ "op": "update_block", "colour": "red" }] })
            ),
            "unknown field \"colour\" in operations[0]; did you mean \"color\"?"
        );
        assert_eq!(
            err(json!({ "note_id": "x", "operations": [{ "op": "update_blok" }] })),
            "operations[0].op must be one of: \"append_markdown\", \"update_block\", \"remove_block\"; got \"update_blok\"; did you mean \"update_block\"?"
        );
        // A near miss is never steered to an op that takes things away.
        assert_eq!(
            err(json!({ "note_id": "x", "operations": [{ "op": "rename_block" }] })),
            "operations[0].op must be one of: \"append_markdown\", \"update_block\", \"remove_block\"; got \"rename_block\"; did you mean \"update_block\"? (to rename the note, set title)"
        );
        assert_eq!(
            err(json!({ "note_id": "x", "operations": [{ "op": "remove_blok" }] })),
            "operations[0].op must be one of: \"append_markdown\", \"update_block\", \"remove_block\"; got \"remove_blok\""
        );
        // Page blocks have no x and y, so a page move gets page advice.
        assert_eq!(
            err(json!({ "note_id": "x", "operations": [{ "op": "move_block" }] })),
            "operations[0].op must be one of: \"append_markdown\", \"update_block\", \"remove_block\"; got \"move_block\"; did you mean \"update_block\"? (a block doesn't move: remove_block it, then insert_after where it should go)"
        );
        // A field the call means to move or change something with points at
        // the update, never at the field that removes it.
        let canvas = json!({
            "type": "object",
            "properties": {
                "update_nodes": { "type": "array" },
                "remove_nodes": { "type": "array" },
                "add_nodes": { "type": "array" }
            }
        });
        assert_eq!(
            check_args("canvas_ops", &canvas, &json!({ "move_nodes": [] })).unwrap_err(),
            "unknown field \"move_nodes\" in canvas_ops; did you mean \"update_nodes\"? (give the item's id with its new x and y)"
        );
        assert_eq!(
            check_args("canvas_ops", &canvas, &json!({ "remove_node": [] })).unwrap_err(),
            "unknown field \"remove_node\" in canvas_ops; known fields: update_nodes, remove_nodes, add_nodes"
        );
        assert_eq!(
            err(json!({ "note_id": "x", "operations": [{}] })),
            "missing required field \"op\" in operations[0]"
        );
        assert_eq!(
            err(json!({ "note_id": "x", "limit": 500 })),
            "limit must be at most 100, got 500"
        );
        assert_eq!(
            err(json!({ "note_id": "x", "limit": "5" })),
            "limit must be a whole number, got a string; send the number without quotes: 5"
        );
        assert_eq!(
            err(json!({ "note_id": "x", "limit": 2.5 })),
            "limit must be a whole number, got a fraction"
        );
        assert_eq!(
            err(json!({ "note_id": "x", "point": [1] })),
            "point needs at least 2 items, got 1"
        );
        assert_eq!(
            err(
                json!({ "note_id": "x", "operations": [{ "op": "update_block", "done": "true" }] })
            ),
            "operations[0].done must be true or false, got a string; send true without quotes"
        );
        assert_eq!(
            err(json!({ "note_id": "x", "alt": 3 })),
            "alt must be a string or null, got a number"
        );
        assert_eq!(
            check_args(
                "list_ai_tags",
                &json!({"type": "object", "properties": {}}),
                &json!({"x": 1})
            )
            .unwrap_err(),
            "unknown field \"x\" in list_ai_tags; it takes no fields"
        );
    }
}
