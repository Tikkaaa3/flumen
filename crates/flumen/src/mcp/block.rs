//! The marked block Connect keeps in an AI app's instructions file
//! (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`, ...): the lines from
//! `<!-- flumen:start -->` to `<!-- flumen:end -->`. An older Focus kept the
//! same block between `<!-- focus:start -->` and `<!-- focus:end -->`, which
//! Connect takes out again ([`remove_legacy_file`]).
//!
//! Only the block is ever changed. Text before and after it keeps every
//! byte, its line ends included. A file without a block gets one at its
//! end. A file whose markers are damaged (one without the other, out of
//! order, or doubled) is refused with a message that says so: Flumen never
//! guesses which text is its own.

use std::path::Path;

pub const START: &str = "<!-- flumen:start -->";
pub const END: &str = "<!-- flumen:end -->";
/// The markers of the block an older Focus wrote, before the rename.
pub const LEGACY_START: &str = "<!-- focus:start -->";
pub const LEGACY_END: &str = "<!-- focus:end -->";

/// A block's start and end marker lines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Marks {
    start: &'static str,
    end: &'static str,
}

const OURS: Marks = Marks {
    start: START,
    end: END,
};
const LEGACY: Marks = Marks {
    start: LEGACY_START,
    end: LEGACY_END,
};

const BOM: char = '\u{feff}';

/// The block's first line when Flumen made the file for it, so taking the
/// block out deletes only a file Flumen made: one the user had, left empty
/// but for the block, stays, empty, as it was.
pub const MADE: &str = "<!-- flumen:made-this-file -->";

/// Why a file's block can't be changed safely.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BlockError {
    /// The file's markers don't make one block.
    Damaged(&'static str),
    /// The file couldn't be read as text, or couldn't be saved.
    Io(String),
}

impl std::fmt::Display for BlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BlockError::Damaged(why) => write!(
                f,
                "its Flumen block is damaged ({why}), so Flumen left it alone. Remove the lines from {START} to {END} by hand, then connect again."
            ),
            BlockError::Io(why) => f.write_str(why),
        }
    }
}

/// Where the block sits in a file: the byte range of its lines, from the
/// start of the start marker's line to just past the end marker's line
/// end.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Span {
    start: usize,
    end: usize,
}

/// A line of `text` and where it starts, with its line end.
fn lines_with_ends(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    text.split_inclusive('\n').map(move |line| {
        let start = at;
        at += line.len();
        (start, line)
    })
}

fn marker_line(line: &str, marks: Marks) -> Option<bool> {
    let line = line.trim();
    if line == marks.start {
        Some(true)
    } else if line == marks.end {
        Some(false)
    } else {
        None
    }
}

/// The block in `text`, if any; an error when its markers are damaged.
/// A marker counts only as a line of its own, so prose that quotes one
/// mid-line is text.
fn find(text: &str, marks: Marks) -> Result<Option<Span>, BlockError> {
    let mut start = None;
    let mut found = None;
    for (at, line) in lines_with_ends(text) {
        match marker_line(line, marks) {
            Some(true) => {
                if start.is_some() {
                    return Err(BlockError::Damaged("a start marker without its end"));
                }
                if found.is_some() {
                    return Err(BlockError::Damaged("two blocks"));
                }
                start = Some(at);
            }
            Some(false) => {
                let Some(begin) = start.take() else {
                    return Err(BlockError::Damaged("an end marker without its start"));
                };
                found = Some(Span {
                    start: begin,
                    end: at + line.len(),
                });
            }
            None => {}
        }
    }
    if start.is_some() {
        return Err(BlockError::Damaged("a start marker without its end"));
    }
    Ok(found)
}

/// The line end the file uses: CRLF when its first line end is one.
fn line_end(text: &str) -> &'static str {
    match text.find('\n') {
        Some(at) if at > 0 && text.as_bytes()[at - 1] == b'\r' => "\r\n",
        Some(_) => "\n",
        None if cfg!(windows) && text.is_empty() => "\r\n",
        None => "\n",
    }
}

/// `body` (lines joined by `\n`, without markers) as a whole block in the
/// file's line ends, ending with one.
fn block_text(body: &str, nl: &str) -> String {
    let mut out = String::new();
    out.push_str(START);
    out.push_str(nl);
    for line in body.lines() {
        out.push_str(line.trim_end_matches('\r'));
        out.push_str(nl);
    }
    out.push_str(END);
    out.push_str(nl);
    out
}

/// `text` with its block holding `body`: replaced inside the markers, or
/// added at the end after a blank line. Everything outside the block is
/// kept as it was.
pub fn upsert(text: &str, body: &str) -> Result<String, BlockError> {
    let (bom, rest) = match text.strip_prefix(BOM) {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let nl = line_end(rest);
    let block = block_text(body, nl);
    let mut out = String::with_capacity(rest.len() + block.len() + 4);
    if bom {
        out.push(BOM);
    }
    match find(rest, OURS)? {
        Some(span) => {
            out.push_str(&rest[..span.start]);
            // The end marker on the file's last line, without a line end:
            // keep it that way.
            let last_has_end = rest[..span.end].ends_with('\n');
            if last_has_end {
                out.push_str(&block);
            } else {
                out.push_str(block.strip_suffix(nl).unwrap_or(&block));
            }
            out.push_str(&rest[span.end..]);
        }
        None => {
            out.push_str(rest);
            if !rest.is_empty() {
                if !rest.ends_with('\n') {
                    out.push_str(nl);
                }
                out.push_str(nl);
            }
            out.push_str(&block);
        }
    }
    Ok(out)
}

/// `text` without its block, or `None` when it has none. A block at the
/// end of the file takes the blank line `upsert` put before it with it.
#[cfg(test)]
pub fn remove(text: &str) -> Result<Option<String>, BlockError> {
    remove_with(text, OURS)
}

fn remove_with(text: &str, marks: Marks) -> Result<Option<String>, BlockError> {
    let (bom, rest) = match text.strip_prefix(BOM) {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let Some(span) = find(rest, marks)? else {
        return Ok(None);
    };
    let mut before = &rest[..span.start];
    let after = &rest[span.end..];
    if after.is_empty() {
        for blank in ["\r\n", "\n"] {
            if before.ends_with(&format!("{blank}{blank}")) || before == blank {
                before = &before[..before.len() - blank.len()];
                break;
            }
        }
    }
    let mut out = String::with_capacity(rest.len());
    if bom {
        out.push(BOM);
    }
    out.push_str(before);
    out.push_str(after);
    Ok(Some(out))
}

/// The body of the block in `text`, if it has one, with `\n` line ends.
#[cfg(test)]
pub fn read(text: &str) -> Result<Option<String>, BlockError> {
    let rest = text.strip_prefix(BOM).unwrap_or(text);
    let Some(span) = find(rest, OURS)? else {
        return Ok(None);
    };
    let inner: Vec<&str> = rest[span.start..span.end]
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    // The line that says Flumen made the file is no part of the body.
    let first = match inner.get(1) {
        Some(line) if line.trim() == MADE => 2,
        _ => 1,
    };
    Ok(Some(
        inner[first.min(inner.len() - 1)..inner.len() - 1].join("\n"),
    ))
}

fn read_file(path: &Path) -> Result<Option<String>, BlockError> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| {
            BlockError::Io(format!(
                "{} isn't UTF-8 text, so Flumen left it alone",
                label(path)
            ))
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(BlockError::Io(format!(
            "Couldn't read {}: {err}",
            label(path)
        ))),
    }
}

fn label(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .unwrap_or_else(|| path.display().to_string())
}

fn save(path: &Path, text: &str) -> Result<(), BlockError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| BlockError::Io(format!("Couldn't create {}: {e}", parent.display())))?;
    }
    let keep = crate::platform::take_over_details;
    flumen_store::write_atomic_through_link(path, text.as_bytes(), keep)
        .map_err(|e| BlockError::Io(format!("Couldn't save {}: {e}", label(path))))
}

/// Writes `body` as the block of the file at `path`, making the file when
/// there is none. Returns whether the file changed.
pub fn upsert_file(path: &Path, body: &str) -> Result<bool, BlockError> {
    let old = read_file(path)?;
    let text = old.as_deref().unwrap_or("");
    // A file Flumen makes keeps saying so in its block.
    let made = match &old {
        None => true,
        Some(text) => block_made_file(text)?,
    };
    let body = match made {
        true => format!("{MADE}\n{body}"),
        false => body.to_owned(),
    };
    let new = upsert(text, &body)?;
    if old.as_deref() == Some(new.as_str()) {
        return Ok(false);
    }
    save(path, &new)?;
    Ok(true)
}

/// Takes the block out of the file at `path`. A file left with nothing in
/// it (Flumen made it) is deleted. Returns whether the file changed.
pub fn remove_file(path: &Path) -> Result<bool, BlockError> {
    remove_file_with(path, OURS)
}

/// Takes the block an older Focus wrote out of the file at `path`, as
/// [`remove_file`] does for Flumen's own: only the lines between Focus's own
/// markers, and the file only when nothing else is left in it.
pub fn remove_legacy_file(path: &Path) -> Result<bool, BlockError> {
    remove_file_with(path, LEGACY)
}

/// Whether the block in `text` says Flumen made its file.
fn block_made_file(text: &str) -> Result<bool, BlockError> {
    let rest = text.strip_prefix(BOM).unwrap_or(text);
    let Some(span) = find(rest, OURS)? else {
        return Ok(false);
    };
    Ok(rest[span.start..span.end]
        .lines()
        .nth(1)
        .is_some_and(|line| line.trim() == MADE))
}

fn remove_file_with(path: &Path, marks: Marks) -> Result<bool, BlockError> {
    let Some(text) = read_file(path)? else {
        return Ok(false);
    };
    // An older Focus's block can't say; its files went when left empty.
    let made = marks != OURS || block_made_file(&text)?;
    let Some(new) = remove_with(&text, marks)? else {
        return Ok(false);
    };
    if new.trim_start_matches(BOM).is_empty() && made {
        return std::fs::remove_file(path)
            .map(|()| true)
            .map_err(|e| BlockError::Io(format!("Couldn't remove {}: {e}", label(path))));
    }
    save(path, &new)?;
    Ok(true)
}

/// Whether the file at `path` holds a block with exactly `body`.
#[cfg(test)]
pub fn file_holds(path: &Path, body: &str) -> bool {
    matches!(read_file(path), Ok(Some(text)) if matches!(read(&text), Ok(Some(found)) if found == body.trim_end_matches('\n')))
}

/// Whether the file at `path` holds a block at all (damaged or not).
pub fn file_has_block(path: &Path) -> bool {
    has_marks(path, OURS)
}

/// Whether the file at `path` still holds a block an older Focus wrote.
pub fn file_has_legacy_block(path: &Path) -> bool {
    has_marks(path, LEGACY)
}

fn has_marks(path: &Path, marks: Marks) -> bool {
    matches!(read_file(path), Ok(Some(text)) if text.lines().any(|line| marker_line(line, marks).is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_focus_wrote_is_taken_out_and_the_rest_of_the_file_stays() {
        let dir = std::env::temp_dir().join(format!(
            "flumen-legacy-block-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("CLAUDE.md");
        let mine = "# My rules\r\n\r\nBe brief.\r\n";
        let old = format!(
            "{mine}\r\n{LEGACY_START}\r\n## Focus\r\n\r\nReach it with the `focus` command.\r\n{LEGACY_END}\r\n"
        );
        std::fs::write(&path, &old).unwrap();
        assert!(file_has_legacy_block(&path));
        assert!(!file_has_block(&path), "Focus's markers aren't Flumen's");
        // The new block goes in beside it, and the old one comes out.
        upsert_file(&path, BODY).unwrap();
        assert!(remove_legacy_file(&path).unwrap());
        let now = std::fs::read_to_string(&path).unwrap();
        assert!(now.starts_with(mine), "the user's lines stay: {now:?}");
        assert!(!now.contains("focus:start") && !now.contains("`focus` command"));
        assert!(file_holds(&path, BODY));
        assert!(
            !remove_legacy_file(&path).unwrap(),
            "nothing left to take out"
        );

        // A file that held only Focus's block goes.
        let only = dir.join("AGENTS.md");
        std::fs::write(&only, format!("{LEGACY_START}\nold\n{LEGACY_END}\n")).unwrap();
        assert!(remove_legacy_file(&only).unwrap());
        assert!(!only.exists());

        // A Focus block with damaged markers is refused and left alone.
        let damaged = dir.join("GEMINI.md");
        let text = format!("keep\n{LEGACY_START}\nno end\n");
        std::fs::write(&damaged, &text).unwrap();
        assert!(remove_legacy_file(&damaged).is_err());
        assert_eq!(std::fs::read_to_string(&damaged).unwrap(), text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    const BODY: &str = "Flumen is your notes app.\nAlways:\n- Use PowerShell.";

    #[test]
    fn a_file_without_a_block_gets_one_at_the_end_and_loses_it_again() {
        for original in [
            "# My rules\n\nBe brief.\n",
            "# My rules\r\n\r\nBe brief.\r\n",
            "# Rules\n\nNo newline at the end",
            "\u{feff}# With a BOM\r\n",
        ] {
            let with = upsert(original, BODY).unwrap();
            assert!(with.starts_with(original), "text before is kept: {with:?}");
            let crlf = original.contains("\r\n");
            assert_eq!(with.contains("\r\n"), crlf, "the file's line ends");
            if crlf {
                assert!(
                    !with.replace("\r\n", "").contains('\n'),
                    "no bare LF: {with:?}"
                );
            }
            assert_eq!(read(&with).unwrap().as_deref(), Some(BODY));
            let without = remove(&with).unwrap().unwrap();
            if original.ends_with('\n') {
                assert_eq!(without, original, "removing gives back the file");
            } else {
                assert_eq!(without, format!("{original}\n"));
            }
        }
    }

    #[test]
    fn an_empty_or_missing_file_holds_only_the_block() {
        let with = upsert("", BODY).unwrap();
        assert!(with.starts_with(START));
        assert_eq!(remove(&with).unwrap().as_deref(), Some(""));
    }

    #[test]
    fn a_rewrite_changes_only_what_is_inside_the_markers() {
        let before = "# Mine\r\nKeep me.\r\n\r\n";
        let after = "\r\n## Later\r\nAnd me, with trailing spaces   \r\n";
        let old_block = "<!-- flumen:start -->\r\nold line\r\n<!-- flumen:end -->\r\n";
        let text = format!("{before}{old_block}{after}");
        let new = upsert(&text, BODY).unwrap();
        assert!(new.starts_with(before) && new.ends_with(after), "{new:?}");
        assert_eq!(read(&new).unwrap().as_deref(), Some(BODY));
        assert!(!new.contains("old line"));
        // Removing a block in the middle leaves both sides exactly.
        assert_eq!(remove(&new).unwrap().unwrap(), format!("{before}{after}"));
        // Writing the same body again changes nothing.
        assert_eq!(upsert(&new, BODY).unwrap(), new);
    }

    #[test]
    fn an_end_marker_on_the_last_line_without_a_line_end_stays_that_way() {
        let text = "a\n<!-- flumen:start -->\nold\n<!-- flumen:end -->";
        let new = upsert(text, "new").unwrap();
        assert_eq!(new, "a\n<!-- flumen:start -->\nnew\n<!-- flumen:end -->");
    }

    #[test]
    fn damaged_or_doubled_markers_are_refused_and_never_guessed() {
        let cases = [
            "x\n<!-- flumen:start -->\nno end\n",
            "x\n<!-- flumen:end -->\nno start\n",
            "<!-- flumen:end -->\n<!-- flumen:start -->\n",
            "<!-- flumen:start -->\n<!-- flumen:start -->\n<!-- flumen:end -->\n",
            "<!-- flumen:start -->\na\n<!-- flumen:end -->\n<!-- flumen:start -->\nb\n<!-- flumen:end -->\n",
        ];
        for text in cases {
            assert!(
                matches!(upsert(text, BODY), Err(BlockError::Damaged(_))),
                "{text:?}"
            );
            assert!(
                matches!(remove(text), Err(BlockError::Damaged(_))),
                "{text:?}"
            );
        }
        let message = upsert(cases[0], BODY).unwrap_err().to_string();
        assert!(message.contains("damaged") && message.contains("left it alone"));
    }

    #[test]
    fn a_marker_quoted_inside_a_line_is_text() {
        let text = "Flumen writes `<!-- flumen:start -->` blocks.\n";
        let new = upsert(text, BODY).unwrap();
        assert!(new.starts_with(text));
        assert_eq!(remove(&new).unwrap().unwrap(), text);
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("flumen-block-{name}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn files_are_made_rewritten_and_removed_and_a_file_flumen_made_goes_away() {
        let dir = scratch("files");
        let mine = dir.join("CLAUDE.md");
        std::fs::write(&mine, "# Mine\r\n").unwrap();
        assert!(upsert_file(&mine, BODY).unwrap());
        assert!(!upsert_file(&mine, BODY).unwrap(), "no change, no write");
        assert!(file_holds(&mine, BODY));
        assert!(upsert_file(&mine, "other").unwrap());
        assert!(!file_holds(&mine, BODY) && file_has_block(&mine));
        assert!(remove_file(&mine).unwrap());
        assert_eq!(std::fs::read_to_string(&mine).unwrap(), "# Mine\r\n");
        assert!(!remove_file(&mine).unwrap());

        let made = dir.join("sub").join("AGENTS.md");
        assert!(upsert_file(&made, BODY).unwrap());
        assert!(remove_file(&made).unwrap());
        assert!(!made.exists(), "a file holding only the block is removed");

        // A file the user had, left empty, stays as it was.
        let empty = dir.join("GEMINI-empty.md");
        std::fs::write(&empty, "").unwrap();
        assert!(upsert_file(&empty, BODY).unwrap());
        assert!(file_holds(&empty, BODY));
        assert!(remove_file(&empty).unwrap());
        assert_eq!(std::fs::read_to_string(&empty).unwrap(), "");
        // One Flumen made keeps saying so through every rewrite.
        let kept = dir.join("kept.md");
        assert!(upsert_file(&kept, BODY).unwrap());
        assert!(upsert_file(&kept, "other").unwrap());
        assert!(file_holds(&kept, "other"));
        assert!(remove_file(&kept).unwrap());
        assert!(!kept.exists());

        let damaged = dir.join("GEMINI.md");
        let text = "mine\n<!-- flumen:start -->\n";
        std::fs::write(&damaged, text).unwrap();
        assert!(upsert_file(&damaged, BODY).is_err());
        assert!(remove_file(&damaged).is_err());
        assert_eq!(std::fs::read_to_string(&damaged).unwrap(), text);

        let binary = dir.join("binary.md");
        std::fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
        assert!(upsert_file(&binary, BODY).is_err());
        assert_eq!(std::fs::read(&binary).unwrap(), vec![0xff, 0xfe, 0x00]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
