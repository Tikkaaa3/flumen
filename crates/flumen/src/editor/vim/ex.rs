//! Vim's patterns and its `:` command line. A pattern is read as Vim's
//! "magic" patterns are, `\<` and `\>` for a word's edges, `\(` `\)` `\|`
//! `\+` `\?` `\{n,m}` for groups and repeats, and made into a `regex`; a
//! pattern with no capital letter ignores case. The command line takes a
//! range and one of a few commands.

use regex::Regex;

/// Vim's pattern as a `regex`. `None` when it is no pattern Rust's regex
/// reads, such as an unclosed group.
pub fn pattern(vim: &str, ignore_case: Option<bool>) -> Option<Regex> {
    let mut out = String::new();
    let mut chars = vim.chars().peekable();
    // Inside `[...]` the characters stand for themselves.
    let mut in_class = false;
    // After `\{`, until its `}`.
    let mut in_repeat = false;
    while let Some(c) = chars.next() {
        if in_class {
            match c {
                ']' => {
                    in_class = false;
                    out.push(']');
                }
                '\\' => match chars.next() {
                    Some(n) => {
                        out.push('\\');
                        out.push(n);
                    }
                    None => out.push_str("\\\\"),
                },
                '[' => out.push_str("\\["),
                _ => out.push(c),
            }
            continue;
        }
        match c {
            '\\' => match chars.next() {
                Some('<' | '>') => out.push_str("\\b"),
                Some(c @ ('(' | ')' | '|' | '+' | '?')) => out.push(c),
                Some('{') => {
                    in_repeat = true;
                    out.push('{');
                }
                Some('=') => out.push('?'),
                Some('}') if in_repeat => {
                    in_repeat = false;
                    out.push('}');
                }
                Some('n') => out.push_str("\\n"),
                Some('t') => out.push_str("\\t"),
                Some(c @ ('d' | 'D' | 'w' | 'W' | 's' | 'S')) => {
                    out.push('\\');
                    out.push(c);
                }
                Some(c) => out.push_str(&regex::escape(&c.to_string())),
                None => out.push_str("\\\\"),
            },
            '[' => {
                in_class = true;
                out.push('[');
                if chars.peek() == Some(&'^') {
                    chars.next();
                    out.push('^');
                }
                if chars.peek() == Some(&']') {
                    chars.next();
                    out.push_str("\\]");
                }
            }
            // `}` after `\{n,m` closes the repeat.
            '}' if in_repeat => {
                in_repeat = false;
                out.push('}');
            }
            '.' | '*' | '^' | '$' => out.push(c),
            _ => out.push_str(&regex::escape(&c.to_string())),
        }
    }
    let fold = ignore_case.unwrap_or_else(|| !vim.chars().any(char::is_uppercase));
    let source = match fold {
        true => format!("(?im){out}"),
        false => format!("(?m){out}"),
    };
    Regex::new(&source).ok()
}

/// A whole word, as `*` and `#` look for it.
pub fn word(text: &str) -> Option<Regex> {
    let fold = !text.chars().any(char::is_uppercase);
    let source = format!("(?m)\\b{}\\b", regex::escape(text));
    let source = match fold {
        true => format!("(?i){source}"),
        false => source,
    };
    Regex::new(&source).ok()
}

/// Vim's replacement text as the `regex` crate's: `&` and `\0` are the
/// whole match, `\1` to `\9` its groups, `\&` a plain `&`, and `\r` (or
/// `\n`) a line break, which splits the line as Enter does.
pub fn replacement(vim: &str) -> String {
    let mut out = String::new();
    let mut chars = vim.chars();
    while let Some(c) = chars.next() {
        match c {
            '&' => out.push_str("${0}"),
            '$' => out.push_str("$$"),
            '\\' => match chars.next() {
                Some(d @ '0'..='9') => out.push_str(&format!("${{{d}}}")),
                Some('t') => out.push('\t'),
                Some('r' | 'n') => out.push('\n'),
                Some('$') => out.push_str("$$"),
                Some(c) => out.push(c),
                None => out.push('\\'),
            },
            _ => out.push(c),
        }
    }
    out
}

/// One end of a range, as typed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Addr {
    /// `.`
    Here,
    /// `$`
    Last,
    /// A line by its number, from 1.
    Line(usize),
    /// `'a`, and `'<` and `'>` for the last Visual selection.
    Mark(char),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Range {
    /// No range: the line the cursor is on.
    Here,
    /// `%`
    All,
    Lines(Addr, Addr),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Ex {
    /// `:w`: notes save themselves.
    Write,
    /// `:q`, `:wq`, and `:x`: close the tab.
    Quit,
    /// `:noh`
    NoHighlight,
    /// `:{n}`, or a range alone: go to its last line.
    Go(Range),
    /// `:s/pattern/replacement/flags`
    Substitute {
        range: Range,
        pattern: String,
        replacement: String,
        every: bool,
        ignore_case: Option<bool>,
    },
}

/// Why a command line did nothing, for the note's foot.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ExError {
    Unknown(String),
    /// `:s` with no pattern or a pattern Rust's regex can't read.
    BadPattern,
}

impl ExError {
    pub fn message(&self) -> String {
        match self {
            ExError::Unknown(text) => format!("Not a command: {text}"),
            ExError::BadPattern => "That pattern can't be read".to_owned(),
        }
    }
}

/// Reads a command line, the text after `:`.
pub fn parse(line: &str) -> Result<Ex, ExError> {
    let text = line.trim();
    let (range, rest) = parse_range(text);
    let rest = rest.trim_start();
    if rest.is_empty() {
        return match range {
            Some(range) => Ok(Ex::Go(range)),
            None => Err(ExError::Unknown(text.to_owned())),
        };
    }
    let range = range.unwrap_or(Range::Here);
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    let after = &rest[name.len()..];
    match name.as_str() {
        "w" | "write" | "up" | "update" if after.trim().is_empty() => Ok(Ex::Write),
        "q" | "quit" | "wq" | "x" | "xit" | "close" if after.trim_start_matches('!').is_empty() => {
            Ok(Ex::Quit)
        }
        "noh" | "nohl" | "nohlsearch" if after.trim().is_empty() => Ok(Ex::NoHighlight),
        "s" | "substitute" => parse_substitute(range, after),
        _ => Err(ExError::Unknown(text.to_owned())),
    }
}

fn parse_range(text: &str) -> (Option<Range>, &str) {
    if let Some(rest) = text.strip_prefix('%') {
        return (Some(Range::All), rest);
    }
    let Some((first, rest)) = parse_addr(text) else {
        return (None, text);
    };
    match rest.strip_prefix(',') {
        Some(after) => match parse_addr(after) {
            Some((last, rest)) => (Some(Range::Lines(first, last)), rest),
            None => (Some(Range::Lines(first.clone(), first)), after),
        },
        None => (Some(Range::Lines(first.clone(), first)), rest),
    }
}

fn parse_addr(text: &str) -> Option<(Addr, &str)> {
    let mut chars = text.chars();
    match chars.next()? {
        '.' => Some((Addr::Here, &text[1..])),
        '$' => Some((Addr::Last, &text[1..])),
        '\'' => {
            let mark = chars.next()?;
            Some((Addr::Mark(mark), &text[1 + mark.len_utf8()..]))
        }
        c if c.is_ascii_digit() => {
            let digits = text.chars().take_while(char::is_ascii_digit).count();
            let line = text[..digits].parse().ok()?;
            Some((Addr::Line(line), &text[digits..]))
        }
        _ => None,
    }
}

/// `/pattern/replacement/flags`, after `s`; any character but a letter, a
/// digit, `\`, `"`, or `|` can stand for `/`.
fn parse_substitute(range: Range, text: &str) -> Result<Ex, ExError> {
    let mut chars = text.chars();
    let Some(sep) = chars.next() else {
        return Err(ExError::BadPattern);
    };
    if sep.is_alphanumeric() || matches!(sep, '\\' | '"' | '|') || sep.is_whitespace() {
        return Err(ExError::Unknown(format!("s{text}")));
    }
    let body = &text[sep.len_utf8()..];
    let mut parts: Vec<String> = vec![];
    let mut part = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                // An escaped separator is the separator itself.
                Some(n) if n == sep => part.push(n),
                Some(n) => {
                    part.push('\\');
                    part.push(n);
                }
                None => part.push('\\'),
            },
            c if c == sep && parts.len() < 2 => parts.push(std::mem::take(&mut part)),
            c => part.push(c),
        }
    }
    parts.push(part);
    let pattern = parts.first().cloned().unwrap_or_default();
    if pattern.is_empty() {
        return Err(ExError::BadPattern);
    }
    let replacement = parts.get(1).cloned().unwrap_or_default();
    let flags = parts.get(2).cloned().unwrap_or_default();
    let mut every = false;
    let mut ignore_case = None;
    for flag in flags.trim().chars() {
        match flag {
            'g' => every = !every,
            'i' => ignore_case = Some(true),
            'I' => ignore_case = Some(false),
            // `e` hides "not found", which is never an error here.
            'e' => {}
            _ => return Err(ExError::Unknown(format!("s{text}"))),
        }
    }
    Ok(Ex::Substitute {
        range,
        pattern,
        replacement,
        every,
        ignore_case,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finds(pattern_text: &str, hay: &str) -> Vec<String> {
        let re = pattern(pattern_text, None).expect("a pattern");
        re.find_iter(hay).map(|m| m.as_str().to_owned()).collect()
    }

    #[test]
    fn magic_patterns_read_as_vim_reads_them() {
        assert_eq!(finds("a.c", "abc a.c"), ["abc", "a.c"]);
        assert_eq!(finds("\\<cat\\>", "cat cats concat cat"), ["cat", "cat"]);
        assert_eq!(finds("\\(ab\\)\\+", "ababx ab"), ["abab", "ab"]);
        assert_eq!(finds("x\\{2}", "x xx xxx"), ["xx", "xx"]);
        assert_eq!(finds("a\\|b", "cab"), ["a", "b"]);
        // `(`, `+`, `?`, `|`, and `{` stand for themselves.
        assert_eq!(finds("f(1+2)?", "f(1+2)?"), ["f(1+2)?"]);
        assert_eq!(finds("[0-9]\\+", "a12b3"), ["12", "3"]);
        assert_eq!(finds("^b", "a\nb"), ["b"]);
    }

    #[test]
    fn a_pattern_without_capitals_ignores_case() {
        assert_eq!(finds("cat", "Cat CAT cat"), ["Cat", "CAT", "cat"]);
        assert_eq!(finds("Cat", "Cat CAT cat"), ["Cat"]);
    }

    #[test]
    fn a_broken_pattern_is_none() {
        assert!(pattern("\\(a", None).is_none());
    }

    #[test]
    fn replacements_take_the_match_and_its_groups() {
        let re = pattern("\\(\\w\\+\\)-\\(\\w\\+\\)", None).expect("a pattern");
        assert_eq!(re.replace("ab-cd", replacement("\\2-\\1")), "cd-ab");
        assert_eq!(re.replace("ab-cd", replacement("[&]")), "[ab-cd]");
        assert_eq!(re.replace("ab-cd", replacement("\\&$1")), "&$1");
        assert_eq!(
            re.replace("ab-cd", replacement("\\1\\r\\2")),
            "ab\ncd",
            "\\r splits the line, as in Vim"
        );
    }

    #[test]
    fn command_lines_read_their_range_and_command() {
        assert_eq!(parse("w"), Ok(Ex::Write));
        assert_eq!(parse("q"), Ok(Ex::Quit));
        assert_eq!(parse("wq"), Ok(Ex::Quit));
        assert_eq!(parse("noh"), Ok(Ex::NoHighlight));
        assert_eq!(
            parse("12"),
            Ok(Ex::Go(Range::Lines(Addr::Line(12), Addr::Line(12))))
        );
        assert_eq!(
            parse("s/a/b/g"),
            Ok(Ex::Substitute {
                range: Range::Here,
                pattern: "a".into(),
                replacement: "b".into(),
                every: true,
                ignore_case: None,
            })
        );
        assert_eq!(
            parse("%s#a/b#c#"),
            Ok(Ex::Substitute {
                range: Range::All,
                pattern: "a/b".into(),
                replacement: "c".into(),
                every: false,
                ignore_case: None,
            })
        );
        assert_eq!(
            parse("'<,'>s/x/y/"),
            Ok(Ex::Substitute {
                range: Range::Lines(Addr::Mark('<'), Addr::Mark('>')),
                pattern: "x".into(),
                replacement: "y".into(),
                every: false,
                ignore_case: None,
            })
        );
        assert_eq!(
            parse("2,$s/a\\/b/c"),
            Ok(Ex::Substitute {
                range: Range::Lines(Addr::Line(2), Addr::Last),
                pattern: "a/b".into(),
                replacement: "c".into(),
                every: false,
                ignore_case: None,
            })
        );
        assert!(matches!(parse("e foo"), Err(ExError::Unknown(_))));
        assert_eq!(parse("s//b/"), Err(ExError::BadPattern));
    }
}
