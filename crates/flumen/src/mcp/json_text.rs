//! Small edits to an AI app's JSON config, made in its text.
//!
//! Only the member being set or removed changes: everything else in the
//! file keeps its bytes, comments, order and layout included. Some apps
//! (VS Code, OpenCode, Gemini CLI) read JSON with comments and trailing
//! commas, so both are read here as those apps read them.
//!
//! Every edit is checked before it is handed back: the new text must read
//! as the old one with exactly that change made, or the edit is refused.

use std::ops::Range;

use serde_json::{Map, Value};

const BOM: char = '\u{feff}';

/// `text` as plain JSON of the same length, its comments and trailing
/// commas made spaces, so a place in one is the same place in the other;
/// and where the trailing commas were.
fn plain(text: &str) -> (String, Vec<usize>) {
    let mut out = text.as_bytes().to_vec();
    let bytes = text.as_bytes();
    let mut commas = Vec::new();
    // The last two bytes that aren't space or comment, and where.
    let mut last: Option<(usize, u8)> = None;
    let mut before_last: Option<u8> = None;
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        let comment_end = match (byte, bytes.get(at + 1)) {
            (b'/', Some(b'/')) => Some(text[at..].find('\n').map_or(bytes.len(), |n| at + n)),
            // One that never closes is left in, and is no JSON.
            (b'/', Some(b'*')) => text[at + 2..].find("*/").map(|n| at + 2 + n + 2),
            _ => None,
        };
        if let Some(end) = comment_end {
            for slot in &mut out[at..end] {
                if !matches!(slot, b'\n' | b'\r') {
                    *slot = b' ';
                }
            }
            at = end;
            continue;
        }
        if byte.is_ascii_whitespace() {
            at += 1;
            continue;
        }
        if matches!(byte, b'}' | b']')
            && let Some((comma, b',')) = last
            && !matches!(before_last, None | Some(b'{' | b'[' | b','))
        {
            out[comma] = b' ';
            commas.push(comma);
        }
        before_last = last.map(|(_, byte)| byte);
        last = Some((at, byte));
        at = match byte {
            b'"' => string_end(bytes, at),
            _ => at + 1,
        };
    }
    // Only whole characters inside comments were replaced, byte by byte.
    let out = String::from_utf8(out).unwrap_or_else(|_| text.to_owned());
    (out, commas)
}

/// Just past the string that opens at `at`.
fn string_end(bytes: &[u8], at: usize) -> usize {
    let mut at = at + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'"' => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

/// `text`'s value, or `None` when there is nothing in it.
pub fn parse(text: &str) -> Result<Option<Value>, serde_json::Error> {
    let (plain, _) = plain(text.trim_start_matches(BOM));
    match plain.trim().is_empty() {
        true => Ok(None),
        false => serde_json::from_str(&plain).map(Some),
    }
}

/// One `"key": value` of an object.
struct Member {
    key: String,
    start: usize,
    value: Range<usize>,
}

/// The members of the object that opens at `open` in valid JSON, and where
/// it closes.
fn members(plain: &str, open: usize) -> (Vec<Member>, usize) {
    let bytes = plain.as_bytes();
    let skip = |mut at: usize| {
        while bytes
            .get(at)
            .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b',' | b':'))
        {
            at += 1;
        }
        at
    };
    let mut found = Vec::new();
    let mut at = skip(open + 1);
    while bytes.get(at) == Some(&b'"') {
        let start = at;
        let key_end = string_end(bytes, at);
        let value = skip(key_end);
        let end = value_end(bytes, value);
        found.push(Member {
            key: serde_json::from_str(&plain[start..key_end]).unwrap_or_default(),
            start,
            value: value..end,
        });
        at = skip(end);
    }
    (found, at)
}

/// Just past the value that starts at `at`.
fn value_end(bytes: &[u8], at: usize) -> usize {
    let mut at = at;
    let mut depth = 0usize;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                at = string_end(bytes, at);
                if depth == 0 {
                    return at;
                }
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' if depth == 0 => return at,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return at + 1;
                }
            }
            b',' if depth == 0 => return at,
            byte if depth == 0 && byte.is_ascii_whitespace() => return at,
            _ => {}
        }
        at += 1;
    }
    at
}

/// The object under `path` in `plain`: where it opens. Of two members with
/// one name the last counts, as every reader of these files has it.
fn object_at(plain: &str, path: &[&str]) -> Option<usize> {
    let mut open = plain.find('{')?;
    for key in path {
        let (found, _) = members(plain, open);
        open = found.into_iter().rfind(|m| m.key == *key)?.value.start;
        if plain.as_bytes().get(open) != Some(&b'{') {
            return None;
        }
    }
    Some(open)
}

/// The spaces and tabs the line that holds `at` starts with.
fn line_indent(plain: &str, at: usize) -> &str {
    let start = plain[..at].rfind('\n').map_or(0, |n| n + 1);
    let line = &plain[start..at];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// What a line comment or a one-line block comment right after `at`, on
/// the same line, takes: it belongs to what comes before it.
fn past_comment(text: &str, at: usize, close: usize) -> usize {
    let rest = &text[at..close];
    let line = &rest[..rest.find('\n').unwrap_or(rest.len())];
    let comment = line.trim_start();
    let begins = at + line.len() - comment.len();
    if comment.starts_with("//") {
        begins + comment.trim_end().len()
    } else if comment.starts_with("/*")
        && let Some(end) = comment.find("*/")
    {
        begins + end + 2
    } else {
        at
    }
}

/// `value` as JSON text, on several lines when `nl` is a line end.
fn render(value: &Value, nl: &str, unit: &str, indent: &str) -> Result<String, String> {
    if nl.is_empty() {
        return serde_json::to_string(value).map_err(|e| e.to_string());
    }
    let mut out = Vec::new();
    let pretty = serde_json::ser::PrettyFormatter::with_indent(unit.as_bytes());
    let mut writer = serde_json::Serializer::with_formatter(&mut out, pretty);
    serde::Serialize::serialize(value, &mut writer).map_err(|e| e.to_string())?;
    let text = String::from_utf8(out).map_err(|e| e.to_string())?;
    // A line end inside a string is written `\n`, so these are all layout.
    Ok(text.replace('\n', &format!("{nl}{indent}")))
}

/// `text` with the member `key` of the object under `path` set to `value`:
/// in place when it is there, else added after the others.
pub fn set(text: &str, path: &[&str], key: &str, value: &Value) -> Result<String, String> {
    let bom = text.len() - text.trim_start_matches(BOM).len();
    let (bom, body) = text.split_at(bom);
    let new = set_in(body, path, key, value)?;
    let mut want = parse(body).map_err(|e| e.to_string())?;
    let object = value_at(want.as_mut(), path).ok_or("it has no such object")?;
    object.insert(key.to_owned(), value.clone());
    checked(&new, want)?;
    Ok(format!("{bom}{new}"))
}

fn set_in(text: &str, path: &[&str], key: &str, value: &Value) -> Result<String, String> {
    let (plain, commas) = plain(text);
    let open = object_at(&plain, path).ok_or("it has no such object")?;
    let (found, close) = members(&plain, open);
    let root = object_at(&plain, &[]).unwrap_or(open);
    let unit = match members(&plain, root).0.first() {
        Some(first) if !line_indent(&plain, first.start).is_empty() => {
            line_indent(&plain, first.start)
        }
        _ => "  ",
    };
    let outer = line_indent(&plain, open);
    // An object written on one line stays on it.
    let nl = match found.is_empty() || plain[open..close].contains('\n') {
        true if text.contains("\r\n") => "\r\n",
        true => "\n",
        false => "",
    };
    if let Some(member) = found.iter().rfind(|m| m.key == key) {
        let indent = line_indent(&plain, member.start);
        let mut out = text.to_owned();
        out.replace_range(member.value.clone(), &render(value, nl, unit, indent)?);
        return Ok(out);
    }
    let last = found.last();
    let indent = match last {
        Some(last) => line_indent(&plain, last.start).to_owned(),
        None => format!("{outer}{unit}"),
    };
    let after = last.map_or(open + 1, |m| m.value.end);
    let trailing = commas.iter().copied().find(|c| (after..close).contains(c));
    let at = past_comment(text, trailing.map_or(after, |c| c + 1), close);
    let name = serde_json::to_string(key).map_err(|e| e.to_string())?;
    let mut out = text[..after].to_owned();
    if last.is_some() && trailing.is_none() {
        out.push(',');
    }
    out.push_str(&text[after..at]);
    if !nl.is_empty() {
        out.push_str(nl);
        out.push_str(&indent);
    }
    out.push_str(&name);
    out.push_str(if nl.is_empty() { ":" } else { ": " });
    out.push_str(&render(value, nl, unit, &indent)?);
    if trailing.is_some() {
        out.push(',');
    }
    if !nl.is_empty() && !text[at..close].contains('\n') {
        out.push_str(nl);
        out.push_str(outer);
    }
    out.push_str(&text[at..]);
    Ok(out)
}

/// `text` without the member `key` of the object under `path`, or `None`
/// when it has none. What [`set`] added goes whole, so the text is as it
/// was before.
pub fn remove(text: &str, path: &[&str], key: &str) -> Result<Option<String>, String> {
    let bom = text.len() - text.trim_start_matches(BOM).len();
    let (bom, body) = text.split_at(bom);
    let mut new = body.to_owned();
    while let Some(next) = remove_in(&new, path, key) {
        new = next;
    }
    if new == body {
        return Ok(None);
    }
    let mut want = parse(body).map_err(|e| e.to_string())?;
    let object = value_at(want.as_mut(), path).ok_or("it has no such object")?;
    object.shift_remove(key);
    checked(&new, want)?;
    Ok(Some(format!("{bom}{new}")))
}

fn remove_in(text: &str, path: &[&str], key: &str) -> Option<String> {
    let (plain, commas) = plain(text);
    let open = object_at(&plain, path)?;
    let (found, close) = members(&plain, open);
    let ix = found.iter().position(|m| m.key == key)?;
    let member = &found[ix];
    let begins = ix.checked_sub(1).map_or(open + 1, |p| found[p].value.end);
    let comma_in = |range: Range<usize>| {
        let real = plain[range.clone()].find(',').map(|n| range.start + n);
        real.or_else(|| commas.iter().copied().find(|c| range.contains(c)))
    };
    let next = found.get(ix + 1).map_or(close, |m| m.start);
    let comma_after = comma_in(member.value.end..next);
    let end = comma_after.map_or(member.value.end, |c| c + 1);
    // The space before it goes too, unless that would pull what follows
    // into a line comment above.
    let line = &text[end..];
    let line = &line[..line.find('\n').unwrap_or(line.len())];
    let keep_break = text[begins..member.start].contains("//") && !line.trim().is_empty();
    let start = match keep_break {
        true => member.start,
        false => begins + text[begins..member.start].trim_end().len(),
    };
    let mut out = text.to_owned();
    out.replace_range(start..end, "");
    // The last one: the comma before it goes with it.
    let mut close = close - (end - start);
    if comma_after.is_none()
        && ix > 0
        && let Some(comma) = comma_in(begins..member.start)
    {
        // Where nothing but space was between, `start` is just past it.
        out.replace_range(comma..comma + 1, "");
        close -= 1;
    }
    if found.len() == 1 && out[open + 1..close].trim().is_empty() {
        out.replace_range(open + 1..close, "");
    }
    Some(out)
}

fn value_at<'a>(root: Option<&'a mut Value>, path: &[&str]) -> Option<&'a mut Map<String, Value>> {
    let mut at = root?;
    for key in path {
        at = at.get_mut(*key)?;
    }
    at.as_object_mut()
}

/// Refuses an edit whose text doesn't read as `want`.
fn checked(new: &str, want: Option<Value>) -> Result<(), String> {
    match parse(new) {
        Ok(got) if got == want => Ok(()),
        _ => Err("the change would have altered other settings".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Every shape a config may have, each with an object `s`.
    const SHAPES: [&str; 17] = [
        "{\n  \"a\": 1,\n  \"s\": {\n    \"x\": { \"command\": \"y\" }\n  }\n}\n",
        "{\r\n\t\"s\": {\r\n\t\t\"x\": 1\r\n\t},\r\n\t\"a\": 1.10\r\n}",
        "{\"s\":{\"x\":1},\"a\":[1,2]}",
        "{ \"s\": { \"x\": 1 } }",
        "{\"a\":\"{ // } \\\" ,\",\"s\":{}}",
        "\u{feff}{\n  \"s\": {}\n}\n",
        "// mine\n{\n  // servers\n  \"s\": {\n    \"x\": 1 // last\n  } // end\n}\n",
        "{\n  \"s\": {\n    \"x\": 1, // last\n  },\n}\n",
        "{\n  \"s\": {\n    \"x\": 1, /* a */\n    // \"y\": 2\n  }\n}\n",
        "{\n  \"s\": {\n    \"x\": 1 /* a\n b */\n  }\n}\n",
        "{\n  \"s\": {\n    // none yet\n  }\n}\n",
        "{\n    \"s\": {\n        \"x\": {\n            \"é\": \"ü\"\n        }\n    } /* ö */\n}",
        "{\n  \"s\": { \"x\": 1 },\n  \"big\": 123456789012345678901234567890\n}",
        "{\n  \"s\": {\n    \"x\": \"}\",\n    \"z\": \"\\\\\"\n  }\n}\n",
        "{\n  \"t\": { \"s\": 1 },\n  \"s\": {\n    \"x\": [\n      1\n    ]\n  }\n}\n",
        "{\"s\":{\"x\":1,},}",
        "{\n\"s\": {\n\"x\": 1\n}\n}\n",
    ];

    #[test]
    fn setting_and_removing_a_member_gives_back_every_byte() {
        let value = json!({ "command": "C:\\F\\f.exe", "args": ["--mcp"] });
        for text in SHAPES {
            let with = set(text, &["s"], "flumen", &value).unwrap();
            let got = parse(&with).unwrap().unwrap();
            assert_eq!(got["s"]["flumen"], value, "{with}");
            assert!(
                !(with.contains("\r\n") && with.replace("\r\n", "").contains('\n')),
                "one kind of line end: {with:?}"
            );
            let without = remove(&with, &["s"], "flumen").unwrap().unwrap();
            assert_eq!(without, text, "from {with}");
            assert_eq!(remove(&without, &["s"], "flumen").unwrap(), None);
            // Setting it again changes only its value.
            let again = set(&with, &["s"], "flumen", &json!(1)).unwrap();
            assert_eq!(remove(&again, &["s"], "flumen").unwrap().unwrap(), text);
        }
    }

    #[test]
    fn a_member_between_others_goes_and_its_neighbours_stay() {
        for (text, want) in [
            (
                "{\n  \"a\": 1,\n  \"f\": {},\n  \"b\": 2\n}",
                "{\n  \"a\": 1,\n  \"b\": 2\n}",
            ),
            ("{\n  \"f\": {},\n  \"b\": 2\n}", "{\n  \"b\": 2\n}"),
            ("{ \"f\": {}, \"b\": 2 }", "{ \"b\": 2 }"),
            // What follows on the line never lands in the comment above.
            (
                "{ // top\n  \"f\": {}, \"b\": 2 }",
                "{ // top\n   \"b\": 2 }",
            ),
            (
                "{ \"a\": 1, // one\n  \"f\": {} }",
                "{ \"a\": 1 // one\n   }",
            ),
            // Two of one name both go.
            ("{\"f\":1,\"b\":2,\"f\":3}", "{\"b\":2}"),
        ] {
            assert_eq!(remove(text, &[], "f").unwrap().as_deref(), Some(want));
        }
    }

    #[test]
    fn text_that_is_no_json_is_refused() {
        for text in [
            "{",
            "{ nope",
            "{ \"a\": 1 /* open }",
            "{,}",
            "{\"a\":1,,}",
            "{\"a\":[,]}",
            "{\"a\" 1}",
            "{\"a\":1} x",
        ] {
            assert!(parse(text).is_err(), "{text}");
            assert!(set(text, &[], "f", &json!(1)).is_err(), "{text}");
        }
        assert_eq!(parse(" // nothing\n").unwrap(), None);
        assert!(set("{\"s\":[]}", &["s"], "f", &json!(1)).is_err());
    }
}
