//! gettext's PO format, as far as the catalogs use it: entries with an
//! optional `msgctxt`, a `msgid`, an optional `msgid_plural`, and either one
//! `msgstr` or one `msgstr[n]` per plural form; `#.` notes for the
//! translator, `#:` places in the code, `#,` flags and `# ` comments. The
//! header is the entry whose `msgid` is empty.

/// One entry of a catalog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub ctx: Option<String>,
    pub id: String,
    pub plural: Option<String>,
    /// The translation: one text, or one per plural form.
    pub strs: Vec<String>,
    /// `#.` lines: the note for the translator.
    pub notes: Vec<String>,
    /// `#:` lines: where the code uses the text.
    pub refs: Vec<String>,
    /// `#,` lines, such as `fuzzy`.
    pub flags: Vec<String>,
    /// `# ` lines: the translator's own comments.
    pub comments: Vec<String>,
}

/// A catalog file: its header and its entries, in order.
#[derive(Clone, Debug, Default)]
pub struct File {
    /// The lines before the header entry that are comments (`# ...`).
    pub preamble: Vec<String>,
    /// The header entry's text, such as `Language: de\n...`.
    pub header: String,
    pub entries: Vec<Entry>,
}

impl File {
    /// A header field's value, such as `Plural-Forms`.
    #[cfg(test)]
    pub fn header_field(&self, name: &str) -> Option<&str> {
        self.header.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == name).then(|| value.trim())
        })
    }
}

/// Which string a quoted line continues.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    None,
    Ctx,
    Id,
    Plural,
    Str(usize),
}

/// Reads a PO file. An error names the line.
pub fn parse(text: &str) -> Result<File, String> {
    let mut file = File::default();
    let mut entry = Entry::default();
    let mut field = Field::None;
    let mut started = false;
    let mut seen_header = false;
    let mut finish = |entry: &mut Entry, started: &mut bool, file: &mut File| {
        if !*started {
            return;
        }
        let done = std::mem::take(entry);
        *started = false;
        if done.id.is_empty() && done.ctx.is_none() && !seen_header {
            seen_header = true;
            file.header = done.strs.into_iter().next().unwrap_or_default();
            file.preamble.extend(done.comments);
        } else {
            file.entries.push(done);
        }
    };
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r').trim();
        let at = |what: &str| format!("line {}: {what}", n + 1);
        if line.is_empty() {
            finish(&mut entry, &mut started, &mut file);
            field = Field::None;
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            // A comment after the entry's strings starts the next entry.
            if field != Field::None {
                finish(&mut entry, &mut started, &mut file);
                field = Field::None;
            }
            started = true;
            if let Some(note) = rest.strip_prefix('.') {
                entry
                    .notes
                    .push(note.strip_prefix(' ').unwrap_or(note).to_owned());
            } else if let Some(place) = rest.strip_prefix(':') {
                entry
                    .refs
                    .extend(place.split_whitespace().map(str::to_owned));
            } else if let Some(flags) = rest.strip_prefix(',') {
                entry
                    .flags
                    .extend(flags.split(',').map(|f| f.trim().to_owned()));
            } else if rest.starts_with('~') || rest.starts_with('|') {
                // Obsolete entries and previous texts are not kept.
            } else {
                entry
                    .comments
                    .push(rest.strip_prefix(' ').unwrap_or(rest).to_owned());
            }
            continue;
        }
        if line.starts_with('"') {
            let text = unquote(line).map_err(|e| at(&e))?;
            match field {
                Field::None => return Err(at("a quoted line with nothing to continue")),
                Field::Ctx => entry.ctx.get_or_insert_default().push_str(&text),
                Field::Id => entry.id.push_str(&text),
                Field::Plural => entry.plural.get_or_insert_default().push_str(&text),
                Field::Str(i) => entry.strs[i].push_str(&text),
            }
            continue;
        }
        let (keyword, rest) = line
            .split_once(char::is_whitespace)
            .ok_or_else(|| at("a keyword without a string"))?;
        let text = unquote(rest.trim()).map_err(|e| at(&e))?;
        // A new entry starts at msgctxt, or at msgid when there was none.
        let starts_entry = keyword == "msgctxt" || (keyword == "msgid" && field != Field::Ctx);
        if starts_entry && matches!(field, Field::Id | Field::Plural | Field::Str(_)) {
            finish(&mut entry, &mut started, &mut file);
        }
        started = true;
        field = match keyword {
            "msgctxt" => {
                entry.ctx = Some(text);
                Field::Ctx
            }
            "msgid" => {
                entry.id = text;
                Field::Id
            }
            "msgid_plural" => {
                entry.plural = Some(text);
                Field::Plural
            }
            "msgstr" => {
                entry.strs = vec![text];
                Field::Str(0)
            }
            keyword => {
                let index = keyword
                    .strip_prefix("msgstr[")
                    .and_then(|k| k.strip_suffix(']'))
                    .and_then(|k| k.parse::<usize>().ok())
                    .ok_or_else(|| at(&format!("unknown keyword {keyword}")))?;
                if index != entry.strs.len() {
                    return Err(at("plural forms out of order"));
                }
                entry.strs.push(text);
                Field::Str(index)
            }
        };
    }
    finish(&mut entry, &mut started, &mut file);
    Ok(file)
}

/// A quoted PO string's text.
fn unquote(quoted: &str) -> Result<String, String> {
    let inner = quoted
        .strip_prefix('"')
        .and_then(|q| q.strip_suffix('"'))
        .ok_or("a string without its quotes")?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            other => return Err(format!("unknown escape \\{}", other.unwrap_or(' '))),
        }
    }
    Ok(out)
}

/// A text as a PO string: quoted and escaped, and split after each line
/// break so a translator sees the lines.
#[cfg(test)]
pub fn quote(text: &str) -> String {
    let escape = |part: &str| {
        let mut out = String::from("\"");
        for c in part.chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\r' => out.push_str("\\r"),
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    };
    let parts: Vec<&str> = text.split_inclusive('\n').collect();
    if parts.len() <= 1 {
        return escape(text);
    }
    let mut out = String::from("\"\"");
    for part in parts {
        out.push('\n');
        out.push_str(&escape(part));
    }
    out
}

/// A catalog file's text, as `parse` reads it back.
#[cfg(test)]
pub fn write(file: &File) -> String {
    let mut out = String::new();
    for line in &file.preamble {
        out.push_str(&comment("#", line));
    }
    out.push_str("msgid \"\"\nmsgstr ");
    out.push_str(&quote(&file.header));
    out.push('\n');
    for entry in &file.entries {
        out.push('\n');
        for line in &entry.comments {
            out.push_str(&comment("#", line));
        }
        for line in &entry.notes {
            out.push_str(&comment("#.", line));
        }
        if !entry.refs.is_empty() {
            out.push_str("#: ");
            out.push_str(&entry.refs.join(" "));
            out.push('\n');
        }
        if !entry.flags.is_empty() {
            out.push_str("#, ");
            out.push_str(&entry.flags.join(", "));
            out.push('\n');
        }
        if let Some(ctx) = &entry.ctx {
            out.push_str(&format!("msgctxt {}\n", quote(ctx)));
        }
        out.push_str(&format!("msgid {}\n", quote(&entry.id)));
        match &entry.plural {
            None => {
                let text = entry.strs.first().map(String::as_str).unwrap_or("");
                out.push_str(&format!("msgstr {}\n", quote(text)));
            }
            Some(plural) => {
                out.push_str(&format!("msgid_plural {}\n", quote(plural)));
                for (i, text) in entry.strs.iter().enumerate() {
                    out.push_str(&format!("msgstr[{i}] {}\n", quote(text)));
                }
            }
        }
    }
    out
}

#[cfg(test)]
fn comment(mark: &str, line: &str) -> String {
    if line.is_empty() {
        format!("{mark}\n")
    } else {
        format!("{mark} {line}\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_catalog_reads_back_what_it_wrote() {
        let file = File {
            preamble: vec!["Flumen".into(), String::new()],
            header: "Language: pl\nPlural-Forms: nplurals=3; plural=0;\n".into(),
            entries: vec![
                Entry {
                    notes: vec!["Button in the Trash dialog".into()],
                    refs: vec!["spaces.rs".into()],
                    id: "Empty \"Trash\"".into(),
                    strs: vec![String::new()],
                    ..Entry::default()
                },
                Entry {
                    ctx: Some("mode".into()),
                    id: "Draw".into(),
                    strs: vec!["Rysuj".into()],
                    flags: vec!["fuzzy".into()],
                    ..Entry::default()
                },
                Entry {
                    id: "{count} note".into(),
                    plural: Some("{count} notes".into()),
                    strs: vec!["a\nb".into(), String::new(), "c\\d".into()],
                    comments: vec!["checked".into()],
                    ..Entry::default()
                },
            ],
        };
        let text = write(&file);
        let back = parse(&text).unwrap();
        assert_eq!(back.header, file.header);
        assert_eq!(back.preamble, file.preamble);
        assert_eq!(back.entries, file.entries);
        assert_eq!(back.header_field("Language"), Some("pl"));
    }

    #[test]
    fn a_broken_catalog_names_its_line() {
        let err = parse("msgid \"a\"\nmsgstr \"b\n").unwrap_err();
        assert!(err.starts_with("line 2:"), "{err}");
        let err = parse("msgid \"a\"\nmsgstr[1] \"b\"\n").unwrap_err();
        assert!(err.contains("out of order"), "{err}");
    }
}
