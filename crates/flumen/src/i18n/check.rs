//! The tests that keep the code, the English template and the catalogs in
//! step, and the one way to update them: `FLUMEN_I18N_UPDATE=1 cargo test
//! -p flumen i18n::check` rewrites `flumen.pot` from the texts the code
//! uses, keeping each entry's note, and every `<code>.po` from the template,
//! keeping each translation.
//!
//! The code's texts are found by reading `src`: every `tr("..")`,
//! `trc("ctx", "..")`, `tx("..")`, `txc("ctx", "..")`, `trf!("..", ..)`,
//! `trcf!("ctx", "..", ..)`, `trn!("..", "..", n)` and `trnc!("ctx", "..",
//! "..", n)` whose texts are written out in place, outside `#[cfg(test)]`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::po::{self, Entry, File};
use super::{Lang, plural};

const UPDATE: &str = "FLUMEN_I18N_UPDATE";
const HOW: &str = "Run `FLUMEN_I18N_UPDATE=1 cargo test -p flumen i18n::check` to update \
                   the template and the catalogs, then write a note for each new entry \
                   in locales/flumen.pot (see locales/README.md).";

fn locales() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("locales")
}

pub(crate) fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// An entry's key: its context and its English.
type Key = (Option<String>, String);

/// A text the code uses.
#[derive(Clone, Debug)]
struct Used {
    plural: Option<String>,
    /// The files that use it, from `src`, in the order first seen.
    files: Vec<String>,
}

// ------------------------------------------------------------ the scanner

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tok {
    Ident(String),
    Str(String),
    Punct(char),
}

/// The tokens of a Rust file that matter here: names, string literals
/// (decoded), and punctuation. Comments, chars and lifetimes are skipped.
pub(crate) fn tokens(src: &str) -> Vec<Tok> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    let n = chars.len();
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    while i < n {
        let c = chars[i];
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            let mut depth = 0;
            while i < n {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Raw strings: r"..", r#".."#, br"..".
        let prev_ident = i > 0 && is_ident(chars[i - 1]);
        if !prev_ident && (c == 'r' || (c == 'b' && chars.get(i + 1) == Some(&'r'))) {
            let mut j = if c == 'b' { i + 2 } else { i + 1 };
            let mut hashes = 0;
            while chars.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if chars.get(j) == Some(&'"') {
                let start = j + 1;
                let mut k = start;
                loop {
                    if k >= n {
                        break;
                    }
                    if chars[k] == '"' && (0..hashes).all(|h| chars.get(k + 1 + h) == Some(&'#')) {
                        break;
                    }
                    k += 1;
                }
                let text: String = chars[start..k.min(n)].iter().collect();
                out.push(Tok::Str(text));
                i = k + 1 + hashes;
                continue;
            }
        }
        if c == '"' || (c == 'b' && !prev_ident && chars.get(i + 1) == Some(&'"')) {
            i += if c == 'b' { 2 } else { 1 };
            let mut text = String::new();
            while i < n && chars[i] != '"' {
                if chars[i] == '\\' {
                    i += 1;
                    match chars.get(i) {
                        Some('n') => text.push('\n'),
                        Some('t') => text.push('\t'),
                        Some('r') => text.push('\r'),
                        Some('0') => text.push('\0'),
                        Some('\\') => text.push('\\'),
                        Some('"') => text.push('"'),
                        Some('\'') => text.push('\''),
                        Some('u') => {
                            let close = (i..n).find(|k| chars[*k] == '}').unwrap_or(n);
                            let hex: String = chars[i + 2..close].iter().collect();
                            if let Some(ch) =
                                u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                            {
                                text.push(ch);
                            }
                            i = close;
                        }
                        Some('x') => {
                            let hex: String = chars[i + 1..i + 3].iter().collect();
                            if let Ok(b) = u8::from_str_radix(&hex, 16) {
                                text.push(char::from(b));
                            }
                            i += 2;
                        }
                        Some('\n') | Some('\r') => {
                            // A line continuation: the break and the next
                            // line's indent are not part of the text.
                            while i + 1 < n && chars[i + 1].is_whitespace() {
                                i += 1;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                } else {
                    text.push(chars[i]);
                    i += 1;
                }
            }
            i += 1;
            out.push(Tok::Str(text));
            continue;
        }
        if c == '\'' {
            // A char literal, or a lifetime.
            if chars.get(i + 1) == Some(&'\\') {
                let close = (i + 2..n).find(|k| chars[*k] == '\'').unwrap_or(n);
                i = close + 1;
            } else if chars.get(i + 2) == Some(&'\'') {
                i += 3;
            } else {
                i += 1;
            }
            continue;
        }
        if is_ident(c) {
            let start = i;
            while i < n && is_ident(chars[i]) {
                i += 1;
            }
            out.push(Tok::Ident(chars[start..i].iter().collect()));
            continue;
        }
        if !c.is_whitespace() {
            out.push(Tok::Punct(c));
        }
        i += 1;
    }
    out
}

/// The tokens with every `#[cfg(test)]` item left out.
pub(crate) fn without_tests(tokens: Vec<Tok>) -> Vec<Tok> {
    let attr = [
        Tok::Punct('#'),
        Tok::Punct('['),
        Tok::Ident("cfg".into()),
        Tok::Punct('('),
        Tok::Ident("test".into()),
        Tok::Punct(')'),
        Tok::Punct(']'),
    ];
    let mut out = vec![];
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i..].starts_with(&attr) {
            let mut j = i + attr.len();
            while j < tokens.len() && tokens[j] != Tok::Punct('{') && tokens[j] != Tok::Punct(';') {
                j += 1;
            }
            if tokens.get(j) == Some(&Tok::Punct('{')) {
                let mut depth = 0;
                while j < tokens.len() {
                    match tokens[j] {
                        Tok::Punct('{') => depth += 1,
                        Tok::Punct('}') => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
            }
            i = j + 1;
            continue;
        }
        out.push(tokens[i].clone());
        i += 1;
    }
    out
}

/// The texts one file's tokens hand to the module: (context, English,
/// English plural).
fn calls(tokens: &[Tok]) -> Vec<(Option<String>, String, Option<String>)> {
    let mut found = vec![];
    let s = |i: usize| match tokens.get(i) {
        Some(Tok::Str(text)) => Some(text.clone()),
        _ => None,
    };
    let p = |i: usize, c: char| tokens.get(i) == Some(&Tok::Punct(c));
    for (i, tok) in tokens.iter().enumerate() {
        let Tok::Ident(name) = tok else { continue };
        if i > 0 && (p(i - 1, '.') || tokens[i - 1] == Tok::Ident("fn".into())) {
            continue;
        }
        let (args, closed) = match name.as_str() {
            "tr" | "tx" | "trc" | "txc" if p(i + 1, '(') => (i + 2, true),
            "trf" | "trcf" | "trn" | "trnc" if p(i + 1, '!') && p(i + 2, '(') => (i + 3, false),
            _ => continue,
        };
        let _ = closed;
        let found_one = match name.as_str() {
            "tr" | "tx" => s(args)
                .filter(|_| p(args + 1, ')') || p(args + 1, ','))
                .map(|text| (None, text, None)),
            "trf" => s(args).map(|text| (None, text, None)),
            "trc" | "txc" | "trcf" => match (s(args), p(args + 1, ','), s(args + 2)) {
                (Some(ctx), true, Some(text)) => Some((Some(ctx), text, None)),
                _ => None,
            },
            "trn" => match (s(args), p(args + 1, ','), s(args + 2)) {
                (Some(one), true, Some(other)) => Some((None, one, Some(other))),
                _ => None,
            },
            "trnc" => match (s(args), s(args + 2), s(args + 4)) {
                (Some(ctx), Some(one), Some(other)) => Some((Some(ctx), one, Some(other))),
                _ => None,
            },
            _ => None,
        };
        found.extend(found_one);
    }
    found
}

/// Every `.rs` file under `dir`, sorted, as paths from `src`.
pub(crate) fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = read.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        // Test-only files hold no interface texts.
        if matches!(name.as_deref(), Some("tests" | "tests.rs" | "check.rs")) {
            continue;
        }
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every text the code uses, in the order first seen, and any text used
/// both as a plural and not.
fn used() -> (Vec<(Key, Used)>, Vec<String>) {
    let root = src();
    let mut files = vec![];
    rust_files(&root, &mut files);
    let mut order: Vec<Key> = vec![];
    let mut map: HashMap<Key, Used> = HashMap::new();
    let mut clashes = vec![];
    for path in files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        for (ctx, id, plural) in calls(&without_tests(tokens(&text))) {
            let key = (ctx, id);
            match map.get_mut(&key) {
                Some(used) => {
                    if used.plural != plural {
                        clashes.push(format!(
                            "\"{}\" is used both as a plural and not ({rel})",
                            key.1
                        ));
                    }
                    if !used.files.contains(&rel) {
                        used.files.push(rel.clone());
                    }
                }
                None => {
                    order.push(key.clone());
                    map.insert(
                        key,
                        Used {
                            plural,
                            files: vec![rel.clone()],
                        },
                    );
                }
            }
        }
    }
    let list = order
        .into_iter()
        .map(|key| {
            let used = map.remove(&key).unwrap_or(Used {
                plural: None,
                files: vec![],
            });
            (key, used)
        })
        .collect();
    (list, clashes)
}

fn key_of(entry: &Entry) -> Key {
    (entry.ctx.clone(), entry.id.clone())
}

fn describe(key: &Key) -> String {
    match &key.0 {
        Some(ctx) => format!("\"{}\" (context \"{ctx}\")", key.1),
        None => format!("\"{}\"", key.1),
    }
}

fn template() -> File {
    po::parse(&std::fs::read_to_string(locales().join("flumen.pot")).unwrap_or_default())
        .unwrap_or_else(|e| panic!("locales/flumen.pot does not parse: {e}"))
}

fn catalog_path(lang: Lang) -> PathBuf {
    locales().join(format!("{}.po", lang.code()))
}

/// The languages with a catalog: every listed one but English.
fn translated() -> impl Iterator<Item = Lang> {
    Lang::LISTED.into_iter().filter(|lang| *lang != Lang::En)
}

// -------------------------------------------------------------- updating

const TEMPLATE_PREAMBLE: &[&str] = &[
    "Flumen's interface texts: the English template.",
    "",
    "Do not edit the entries by hand: the code is their source. Run",
    "`FLUMEN_I18N_UPDATE=1 cargo test -p flumen i18n::check` after changing a",
    "text in the code. Each entry's `#.` note is written here and kept by the",
    "update; locales/README.md has the glossary and the rules.",
];

fn template_header() -> String {
    "Project-Id-Version: Flumen\n\
     MIME-Version: 1.0\n\
     Content-Type: text/plain; charset=UTF-8\n\
     Content-Transfer-Encoding: 8bit\n\
     Language: en\n\
     Plural-Forms: nplurals=2; plural=(n != 1);\n"
        .into()
}

fn catalog_header(lang: Lang) -> String {
    format!(
        "Project-Id-Version: Flumen\n\
         MIME-Version: 1.0\n\
         Content-Type: text/plain; charset=UTF-8\n\
         Content-Transfer-Encoding: 8bit\n\
         Language: {}\n\
         Plural-Forms: {}\n",
        lang.code(),
        plural::header(lang)
    )
}

fn catalog_preamble(lang: Lang) -> Vec<String> {
    let mut lines = vec![
        format!("Flumen's interface texts in {}.", lang.native_name()),
        String::new(),
        "Read locales/README.md first: its glossary and rules apply here.".into(),
        "Fill each msgstr; one left empty shows in English. Keep every {named}".into(),
        "place exactly as the English has it.".into(),
        String::new(),
        "A plural entry holds one form per plural category of this language:".into(),
    ];
    lines.extend(plural::examples(lang));
    lines
}

/// Rewrites the template from the code and every catalog from the
/// template.
fn update(used: &[(Key, Used)]) {
    let old = template();
    let notes: HashMap<Key, Vec<String>> = old
        .entries
        .iter()
        .map(|e| (key_of(e), e.notes.clone()))
        .collect();
    let entries: Vec<Entry> = used
        .iter()
        .map(|(key, used)| Entry {
            ctx: key.0.clone(),
            id: key.1.clone(),
            plural: used.plural.clone(),
            strs: match used.plural {
                Some(_) => vec![String::new(), String::new()],
                None => vec![String::new()],
            },
            notes: notes.get(key).cloned().unwrap_or_default(),
            refs: used.files.clone(),
            ..Entry::default()
        })
        .collect();
    let template = File {
        preamble: TEMPLATE_PREAMBLE.iter().map(|l| (*l).to_owned()).collect(),
        header: template_header(),
        entries,
    };
    std::fs::write(locales().join("flumen.pot"), po::write(&template)).unwrap();
    for lang in translated() {
        let path = catalog_path(lang);
        let old: HashMap<Key, Entry> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| po::parse(&text).ok())
            .map(|file| file.entries.into_iter().map(|e| (key_of(&e), e)).collect())
            .unwrap_or_default();
        let forms = plural::forms(lang).len();
        let entries = template
            .entries
            .iter()
            .map(|entry| {
                let before = old
                    .get(&key_of(entry))
                    .filter(|b| b.plural.is_some() == entry.plural.is_some());
                let mut strs = before.map(|b| b.strs.clone()).unwrap_or_default();
                let want = if entry.plural.is_some() { forms } else { 1 };
                strs.resize(want, String::new());
                Entry {
                    strs,
                    comments: before.map(|b| b.comments.clone()).unwrap_or_default(),
                    flags: before.map(|b| b.flags.clone()).unwrap_or_default(),
                    ..entry.clone()
                }
            })
            .collect();
        let file = File {
            preamble: catalog_preamble(lang),
            header: catalog_header(lang),
            entries,
        };
        std::fs::write(&path, po::write(&file)).unwrap();
    }
}

// ----------------------------------------------------------------- tests

/// With `FLUMEN_I18N_UPDATE` set, updates the files once, before any test
/// reads them.
fn updated() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var_os(UPDATE).is_some() {
            update(&used().0);
        }
    });
}

#[test]
fn the_template_holds_every_text_the_code_uses_and_no_other() {
    updated();
    let (used, clashes) = used();
    assert!(clashes.is_empty(), "{}", clashes.join("\n"));
    let template = template();
    let in_template: HashMap<Key, &Entry> =
        template.entries.iter().map(|e| (key_of(e), e)).collect();
    let in_code: HashSet<&Key> = used.iter().map(|(key, _)| key).collect();
    let mut problems = vec![];
    for (key, used) in &used {
        match in_template.get(key) {
            None => problems.push(format!(
                "{} is used in {} but missing from locales/flumen.pot",
                describe(key),
                used.files.join(", ")
            )),
            Some(entry) if entry.plural != used.plural => problems.push(format!(
                "{} in locales/flumen.pot has another plural than {} gives it",
                describe(key),
                used.files.join(", ")
            )),
            Some(_) => {}
        }
    }
    for entry in &template.entries {
        if !in_code.contains(&key_of(entry)) {
            problems.push(format!(
                "{} is in locales/flumen.pot but the code no longer uses it",
                describe(&key_of(entry))
            ));
        }
    }
    assert!(problems.is_empty(), "{}\n\n{HOW}", problems.join("\n"));
}

#[test]
fn every_catalog_parses_and_holds_the_templates_entries() {
    updated();
    let template = template();
    let keys: BTreeMap<Key, &Entry> = template.entries.iter().map(|e| (key_of(e), e)).collect();
    let mut problems = vec![];
    for lang in translated() {
        let path = format!("locales/{}.po", lang.code());
        let text = std::fs::read_to_string(catalog_path(lang)).unwrap_or_default();
        let file = match po::parse(&text) {
            Ok(file) => file,
            Err(e) => {
                problems.push(format!("{path} does not parse: {e}"));
                continue;
            }
        };
        if file.header_field("Language") != Some(lang.code()) {
            problems.push(format!("{path}'s header names another language"));
        }
        if file.header_field("Plural-Forms") != Some(plural::header(lang)) {
            problems.push(format!(
                "{path}'s Plural-Forms should be \"{}\"",
                plural::header(lang)
            ));
        }
        let mut seen = HashSet::new();
        for entry in &file.entries {
            let key = key_of(entry);
            if !seen.insert(key.clone()) {
                problems.push(format!("{path} holds {} twice", describe(&key)));
            }
            match keys.get(&key) {
                None => problems.push(format!(
                    "{path} holds {}, which the template does not",
                    describe(&key)
                )),
                Some(english) if english.plural != entry.plural => problems.push(format!(
                    "{path}: {}'s plural differs from the template's",
                    describe(&key)
                )),
                Some(_) => {}
            }
        }
        for key in keys.keys() {
            if !seen.contains(key) {
                problems.push(format!("{path} lacks {}", describe(key)));
            }
        }
    }
    assert!(problems.is_empty(), "{}\n\n{HOW}", problems.join("\n"));
}

#[test]
fn a_translation_keeps_the_named_places_of_its_english() {
    updated();
    let mut problems = vec![];
    for lang in translated() {
        let path = format!("locales/{}.po", lang.code());
        let text = std::fs::read_to_string(catalog_path(lang)).unwrap_or_default();
        let Ok(file) = po::parse(&text) else { continue };
        let forms = plural::forms(lang);
        for entry in &file.entries {
            let mut english: Vec<&str> = super::places(&entry.id);
            if let Some(other) = &entry.plural {
                english.extend(super::places(other));
            }
            english.sort_unstable();
            english.dedup();
            for (i, text) in entry.strs.iter().enumerate() {
                if text.is_empty() {
                    continue;
                }
                let mut places = super::places(text);
                places.sort_unstable();
                places.dedup();
                // A form for exactly zero, one or two may say the number in
                // words instead of `{count}`.
                let wordy = entry.plural.is_some()
                    && matches!(
                        forms.get(i),
                        Some(
                            plural::Category::Zero | plural::Category::One | plural::Category::Two
                        )
                    );
                let expected: Vec<&str> = english
                    .iter()
                    .copied()
                    .filter(|p| !(wordy && *p == "count" && !places.contains(&"count")))
                    .collect();
                if places != expected {
                    problems.push(format!(
                        "{path}: {}'s translation has the places {places:?}, the English {english:?}",
                        describe(&key_of(entry))
                    ));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Every catalog, by its path and its entries.
fn catalogs() -> Vec<(Lang, String, Vec<Entry>)> {
    translated()
        .map(|lang| {
            let text = std::fs::read_to_string(catalog_path(lang)).unwrap_or_default();
            let entries = po::parse(&text)
                .map(|file| file.entries)
                .unwrap_or_default();
            (lang, format!("locales/{}.po", lang.code()), entries)
        })
        .collect()
}

/// The shortcuts a text names, sorted: `Ctrl+Shift+K`, and alone the keys
/// whose names are no word of any language ("Alt text" is an image's).
/// "Ctrl+click" is a hand's, said in the language's words.
fn shortcuts(text: &str) -> Vec<String> {
    const MODIFIERS: [&str; 4] = ["Ctrl", "Shift", "Alt", "Win"];
    const ALONE: [&str; 3] = ["Shift", "Esc", "Backspace"];
    const KEYS: [&str; 12] = [
        "Enter",
        "Tab",
        "Space",
        "Delete",
        "Backspace",
        "Home",
        "End",
        "Esc",
        "Up",
        "Down",
        "Left",
        "Right",
    ];
    let key = |last: &str| {
        let mut chars = last.chars();
        let first = chars
            .next()
            .is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        KEYS.contains(&last) || (first && chars.all(|c| c.is_ascii_digit()))
    };
    let mut found: Vec<String> = text
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '+'))
        .filter(|word| {
            let mut parts = word.split('+');
            match (parts.next(), parts.next_back()) {
                (Some(first), Some(last)) => MODIFIERS.contains(&first) && key(last),
                (Some(alone), None) => ALONE.contains(&alone),
                _ => false,
            }
        })
        .map(str::to_owned)
        .collect();
    found.sort();
    found.dedup();
    found
}

#[test]
fn a_translation_names_the_shortcuts_of_its_english() {
    assert_eq!(
        shortcuts("Press Ctrl+Shift+K, or Esc; Ctrl+click, Ctrl+t\u{131}kla, delete"),
        ["Ctrl+Shift+K", "Esc"]
    );
    updated();
    let mut problems = vec![];
    for (_, path, entries) in catalogs() {
        for entry in entries {
            let english = shortcuts(&entry.id);
            for text in entry.strs.iter().filter(|s| !s.is_empty()) {
                let said = shortcuts(text);
                if said != english {
                    problems.push(format!(
                        "{path}: {} names {english:?}, its translation {said:?}",
                        describe(&key_of(&entry))
                    ));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn a_translation_keeps_the_ellipsis_and_the_outer_spaces_of_its_english() {
    /// Between the items of a list, where Chinese and Japanese put a mark
    /// of their own with no space.
    const BETWEEN: [&str; 4] = [", ", "; ", ", or ", " and "];
    updated();
    let mut problems = vec![];
    for (_, path, entries) in catalogs() {
        for entry in entries {
            let id = &entry.id;
            for text in entry.strs.iter().filter(|s| !s.is_empty()) {
                if id.ends_with('\u{2026}') != text.ends_with('\u{2026}')
                    || (text.contains("...") && !id.contains("..."))
                {
                    problems.push(format!(
                        "{path}: {} and its translation {text:?} differ in their ellipsis",
                        describe(&key_of(&entry))
                    ));
                }
                let outer = |s: &str| {
                    (
                        s.starts_with(char::is_whitespace),
                        s.ends_with(char::is_whitespace),
                    )
                };
                if outer(id) != outer(text) && !BETWEEN.contains(&id.as_str()) {
                    problems.push(format!(
                        "{path}: {} and its translation {text:?} differ in their outer spaces",
                        describe(&key_of(&entry))
                    ));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Names, units and the key names catalogs keep, the same in every language.
const NAMES: &str = "Ctrl PDF PDFs JSON Canvas Markdown Flumen Google TSV px MB KB min h m byte";
/// The words each language shares with English. A text that is the same as
/// its English must be made of these alone.
const SHARED: &[(&str, &str)] = &[
    (
        "de",
        "A Apps April August Board Box Code Countdown Details Dock Ellipse Filter Format Fr Hand in Indigo Label Labels Lasso Link Links Mo Name November Orange Playlist Pomodoro Sa September System Tab Tabs Tag Tags Text Timer Transparent Zoom",
    ),
    (
        "es",
        "Apps bytes Calendar Dock editor General Pomodoro Zoom",
    ),
    (
        "fr",
        "Apps Capture Code copies Danger Description Dock due Ellipse Format Image image images Images Indigo Lasso note Note Notes notes Orange Page Pages Pause Playlist Pomodoro Q Question Rectangle Services Sessions Style Transparent Versions Zoom",
    ),
    (
        "id",
        "Amber Apr April block detail Dock Edit editor Feb File Filter folder Folder Format interval Jan Jul Jun label Label Mar Nov November Pomodoro Sep September Stopwatch Tab tag Tag timer Timer Tip Violet Visual Zoom",
    ),
    (
        "it",
        "Backup Calendar Card Dock editor File Flashcard Focus Link note Playlist Pomodoro Tab tag Tag timer Timer Zoom",
    ),
    (
        "nl",
        "A Amber Apps bytes Checklist code Code d detail Details details Dock editor Filter Flashcard Flashcards Focus Hand Help in Indigo Inline interval item items Label Labels Lasso Link Links Open Pen Pomodoro Recent Stopwatch Tab tag Tag Tags tags timer Timer Tip Violet w Zoom",
    ),
    (
        "pl",
        "Folder folder Format Gradient Lasso Link Pomodoro Start Tab tag Tag Timer timer Zoom",
    ),
    (
        "pt-BR",
        "Apps Backup bytes Dock editor Flashcard Flashcards Link Links Playlist Pomodoro Zoom",
    ),
    ("tr", "block Dock Mar May Pomodoro Visual"),
    ("vi", "block Dock Pomodoro Tab Visual"),
];

#[test]
fn a_text_left_as_its_english_uses_only_words_the_languages_share() {
    updated();
    let mut problems = vec![];
    for (lang, path, entries) in catalogs() {
        let shared: HashSet<&str> = SHARED
            .iter()
            .filter(|(code, _)| *code == lang.code())
            .flat_map(|(_, words)| words.split(' '))
            .chain(NAMES.split(' '))
            .collect();
        for entry in entries {
            let same = |s: &&String| **s == entry.id || Some(*s) == entry.plural.as_ref();
            for text in entry.strs.iter().filter(same) {
                let mut words = text.clone();
                for place in super::places(text) {
                    words = words.replace(&format!("{{{place}}}"), " ");
                }
                let left: Vec<&str> = words
                    .split(|c: char| !c.is_alphabetic())
                    .filter(|word| !word.is_empty() && !shared.contains(word))
                    .collect();
                if !left.is_empty() {
                    problems.push(format!(
                        "{path}: {} is still in English ({})",
                        describe(&key_of(&entry)),
                        left.join(", ")
                    ));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn a_plural_entry_holds_every_form_its_language_needs() {
    updated();
    let mut problems = vec![];
    for lang in translated() {
        let path = format!("locales/{}.po", lang.code());
        let text = std::fs::read_to_string(catalog_path(lang)).unwrap_or_default();
        let Ok(file) = po::parse(&text) else { continue };
        let forms = plural::forms(lang).len();
        for entry in &file.entries {
            let want = if entry.plural.is_some() { forms } else { 1 };
            if entry.strs.len() != want {
                problems.push(format!(
                    "{path}: {} has {} forms, its language needs {want}",
                    describe(&key_of(entry)),
                    entry.strs.len()
                ));
            }
            let filled = entry.strs.iter().filter(|s| !s.is_empty()).count();
            if filled != 0 && filled != entry.strs.len() {
                problems.push(format!(
                    "{path}: {} fills only some of its forms",
                    describe(&key_of(entry))
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// The files whose texts a Mac never shows: Windows' own, and the parts a
/// Mac's Flumen doesn't have. A part a Mac gets leaves this list, and
/// `a_text_a_mac_shows_names_no_windows` then says which of its texts need
/// a Mac's words.
fn is_windows_only(file: &str) -> bool {
    [
        "platform/windows/",
        "platform/tray.rs",
        "float/",
        "calendars/",
        "calendars.rs",
        "mcp/",
    ]
    .iter()
    .any(|part| file.starts_with(part))
}

/// Whether `text` names Windows, or calls the computer a PC, as only a text
/// for Windows may. Some languages write a name right against their own
/// letters, so only a Latin letter or a digit beside it makes another word.
fn names_windows(text: &str) -> bool {
    let apart = |c: Option<char>| !c.is_some_and(|c| c.is_ascii_alphanumeric());
    ["Windows", "Direct3D", "PC", "pc", "\u{41f}\u{41a}"]
        .iter()
        .flat_map(|name| text.match_indices(name))
        .any(|(at, name)| {
            apart(text[..at].chars().next_back()) && apart(text[at + name.len()..].chars().next())
        })
}

#[test]
fn a_text_a_mac_shows_names_no_windows() {
    for named in [
        "Restart your PC.",
        "Windows-Einstellungen",
        "op je pc staan",
        "\u{43d}\u{430} \u{41f}\u{41a}",
        "PC\u{c758}",
    ] {
        assert!(names_windows(named), "{named}");
    }
    for plain in [
        "Close every Flumen window",
        "\u{43f}\u{430}\u{43f}\u{43a}\u{430}",
        "opciones",
    ] {
        assert!(!names_windows(plain), "{plain}");
    }
    updated();
    // The recorder of the companion's shortcut, which Settings leaves out
    // with the rest of the companion.
    let hidden = [
        "Windows refused this shortcut",
        "Use Ctrl, Alt, or Win with a letter, digit, F key, or Space.",
    ];
    let shown = |entry: &Entry| {
        !hidden.contains(&entry.id.as_str()) && !entry.refs.iter().all(|file| is_windows_only(file))
    };
    let english = ("locales/flumen.pot".to_owned(), template().entries);
    let translated = catalogs()
        .into_iter()
        .map(|(_, path, entries)| (path, entries));
    let mut problems = vec![];
    for (path, entries) in std::iter::once(english).chain(translated) {
        for entry in entries.iter().filter(|entry| shown(entry)) {
            let texts = entry.strs.iter().chain([&entry.id]).chain(&entry.plural);
            if texts.into_iter().any(|text| names_windows(text)) {
                problems.push(format!(
                    "{path}: {} names Windows, but a Mac shows it too",
                    describe(&key_of(entry))
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn every_short_or_patterned_text_carries_a_note() {
    updated();
    let template = template();
    let mut problems = vec![];
    for entry in &template.entries {
        let note = entry.notes.join(" ");
        let words = entry.id.split_whitespace().count();
        if words < 3 && note.trim().is_empty() {
            problems.push(format!(
                "{} is short and has no note in locales/flumen.pot",
                describe(&key_of(entry))
            ));
            continue;
        }
        let mut places = super::places(&entry.id);
        if let Some(other) = &entry.plural {
            places.extend(super::places(other));
        }
        for place in places {
            if !note.contains(&format!("{{{place}}}")) {
                problems.push(format!(
                    "{}'s note in locales/flumen.pot does not say what {{{place}}} holds",
                    describe(&key_of(entry))
                ));
            }
        }
    }
    problems.dedup();
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn the_scanner_finds_each_form_of_call() {
    let text = r#"
        const T: &str = tx("Hand");
        fn f() {
            tr("Close tab");
            trc("mode", "Draw");
            trf!("{title}. Click to rename", title = t);
            trn!("{count} note", "{count} notes", n);
            trnc!("days", "{count} day", "{count} days", n);
            let a = txc("month", "May");
            x.tr("not this");
            tr(label);
            // tr("nor this")
        }
        #[cfg(test)]
        mod tests { fn g() { tr("nor a test's"); } }
    "#;
    let found = calls(&without_tests(tokens(text)));
    let ids: Vec<(Option<&str>, &str, Option<&str>)> = found
        .iter()
        .map(|(c, i, p)| (c.as_deref(), i.as_str(), p.as_deref()))
        .collect();
    assert_eq!(
        ids,
        [
            (None, "Hand", None),
            (None, "Close tab", None),
            (Some("mode"), "Draw", None),
            (None, "{title}. Click to rename", None),
            (None, "{count} note", Some("{count} notes")),
            (Some("days"), "{count} day", Some("{count} days")),
            (Some("month"), "May", None),
        ]
    );
}

#[test]
fn the_pseudo_language_covers_the_template_and_keeps_places() {
    updated();
    let catalog = super::Catalog::pseudo();
    let template = template();
    assert_eq!(catalog.total, template.entries.len());
    for entry in &template.entries {
        let Some(super::Msg::One(text) | super::Msg::Plural([text, ..])) =
            catalog.get(entry.ctx.as_deref().unwrap_or(""), &entry.id)
        else {
            panic!("{} has no pseudo text", describe(&key_of(entry)));
        };
        let mut a = super::places(text);
        let mut b = super::places(&entry.id);
        a.sort_unstable();
        b.sort_unstable();
        assert_eq!(a, b, "{}", describe(&key_of(entry)));
    }
}
