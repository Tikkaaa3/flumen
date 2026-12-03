//! Vim's macros, `:` command line, marks, the screen's lines, Insert's
//! `Ctrl+W`, Visual block, and puts into a table's cells, on top of the
//! engine's motions and operators.

use super::*;

impl Vim {
    /// `@{register}`, `count` times: the keys `q` recorded there, or the
    /// register's text read as keys. `@@` plays the last one again and
    /// `@:` the last command line.
    pub(super) fn play(&mut self, host: &mut impl Host, name: char, count: usize) {
        let name = match name {
            '@' => match self.last_played {
                Some(name) => name,
                None => return,
            },
            name => name,
        };
        self.last_played = Some(name);
        let keys = match name {
            ':' => None,
            name => match macro_keys(name.to_ascii_lowercase()) {
                Some(keys) => Some(keys),
                None => return,
            },
        };
        if self.playing >= MOST_DEPTH {
            self.failed = true;
            return;
        }
        if self.playing == 0 {
            self.played = 0;
            self.play_start = text_size(host.doc());
        }
        self.playing += 1;
        // One `@`, with its count and every macro it plays, is one undo
        // step, so a long run can't push the note's text out of undo.
        host.hold();
        match keys {
            Some(keys) => self.play_keys(host, &keys, count),
            None => self.play_ex(host, count),
        }
        host.release();
        self.playing -= 1;
    }

    /// The keys of a macro, `count` times, until a command fails, the key
    /// budget runs out, or the note grows too long. Its length is checked
    /// after each key that changed the note, so a macro that doubles the
    /// note stops at the first key past the limit.
    fn play_keys(&mut self, host: &mut impl Host, keys: &[Key], count: usize) {
        for _ in 0..count {
            for &key in keys {
                if self.played >= MOST_PLAYED || self.failed {
                    return;
                }
                self.played += 1;
                let rev = host.doc().rev();
                if !self.key(key, host) {
                    host.pass(key);
                }
                if host.doc().rev() != rev && self.too_long(host) {
                    return;
                }
            }
        }
    }

    /// `@:`: the last command line, `count` times, each run counted as a
    /// key against the budget. It stops when the line fails, as when its
    /// pattern isn't found, or when the note grows too long.
    fn play_ex(&mut self, host: &mut impl Host, count: usize) {
        let Some(line) = self.last_ex.clone() else {
            return;
        };
        for _ in 0..count {
            if self.played >= MOST_PLAYED || self.failed {
                return;
            }
            self.played += 1;
            let flat = self.flat(host);
            let Some(cursor) = self.cursor(host, &flat) else {
                return;
            };
            self.run_ex(host, &flat, cursor, &line);
            if self.too_long(host) {
                return;
            }
        }
    }

    /// Whether the note's text grew too long while `@` played, which stops
    /// it with a message: past `MOST_TEXT` bytes more than it began with,
    /// or for a note longer than that, past twice its length.
    fn too_long(&mut self, host: &mut impl Host) -> bool {
        let start = self.play_start;
        let most = (start + MOST_TEXT).max(start * 2);
        let long = text_size(host.doc()) > most;
        if long {
            self.failed = true;
            self.message = Some("Stopped: the note grew too long".to_owned());
        }
        long
    }

    /// Runs a command line, the text after `:`.
    pub(super) fn run_ex(&mut self, host: &mut impl Host, flat: &Flat, cursor: usize, line: &str) {
        let parsed = match ex::parse(line) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.message = Some(error.message());
                self.failed = true;
                return;
            }
        };
        self.last_ex = Some(line.to_owned());
        set_register(':', Yank::plain(line.to_owned(), false));
        if matches!(self.mode, Mode::Visual { .. }) {
            self.end_visual();
        }
        match parsed {
            Ex::Write => self.message = Some("Notes save as you write".to_owned()),
            Ex::Quit => host.close(),
            // Matches are never lit, as Vim's `nohlsearch`, so there is
            // nothing to put out.
            Ex::NoHighlight => {}
            Ex::Go(range) => {
                let Some((_, last)) = self.ex_lines(flat, cursor, &range) else {
                    self.message = Some("No such mark".to_owned());
                    self.failed = true;
                    return;
                };
                self.jumped = Some(flat.point(cursor));
                self.place(host, flat, flat.first_blank_free(last));
            }
            Ex::Substitute {
                range,
                pattern,
                replacement,
                every,
                ignore_case,
            } => {
                let Some((first, last)) = self.ex_lines(flat, cursor, &range) else {
                    self.message = Some("No such mark".to_owned());
                    self.failed = true;
                    return;
                };
                let Some(found) = ex::pattern(&pattern, ignore_case) else {
                    self.message = Some(ex::ExError::BadPattern.message());
                    self.failed = true;
                    return;
                };
                let with = ex::replacement(&replacement);
                self.substitute(host, flat, (first, last), &found, &with, every, &pattern);
            }
        }
    }

    /// `:s` on the lines from `first` to `last`, by their starts.
    #[allow(clippy::too_many_arguments)]
    fn substitute(
        &mut self,
        host: &mut impl Host,
        flat: &Flat,
        (first, last): (usize, usize),
        found: &regex::Regex,
        with: &str,
        every: bool,
        typed: &str,
    ) {
        let mut lines = vec![];
        let mut line = first;
        loop {
            lines.push(line);
            let next = flat.line_by(line, 1);
            if line >= last || next == line {
                break;
            }
            line = next;
        }
        host.hold();
        let (mut made, mut changed, mut last_changed) = (0, 0, None);
        for &line in lines.iter().rev() {
            let text = &flat.text[line..flat.line_end(line)];
            let in_table = host
                .doc()
                .block(flat.span_of(line).block)
                .is_some_and(|block| block.kind().is_table());
            let mut matches = vec![];
            for caps in found.captures_iter(text) {
                let Some(whole) = caps.get(0) else {
                    continue;
                };
                let mut out = String::new();
                caps.expand(with, &mut out);
                // A table's tabs and line breaks are its cells and rows.
                if in_table {
                    out = out.replace(['\t', '\n'], " ");
                }
                matches.push((whole.start(), whole.end(), out));
                if !every {
                    break;
                }
            }
            if matches.is_empty() {
                continue;
            }
            changed += 1;
            made += matches.len();
            last_changed.get_or_insert(line_number(flat, line));
            for (a, b, out) in matches.into_iter().rev() {
                match out.is_empty() {
                    true => {
                        delete_chars(host, flat, line + a, line + b);
                    }
                    false => {
                        let (pa, pb) = (flat.point(line + a), flat.point(line + b));
                        host.set_selection(Selection::caret(pa), false);
                        let Some(range) = host.doc().range(pa, pb) else {
                            continue;
                        };
                        // The new text takes the marks of the first
                        // character it replaces, and a link that covered
                        // the whole match covers what replaces it.
                        let (marks, link) = match host.doc().block(pa.block) {
                            Some(block) if pa.offset < pb.offset => (
                                block.marks().inherited_at(pa.offset + 1),
                                block
                                    .marks()
                                    .links()
                                    .iter()
                                    .find(|link| link.start <= pa.offset && pb.offset <= link.end)
                                    .map(|link| link.target.clone()),
                            ),
                            _ => (host.doc().inherited_marks(pa), None),
                        };
                        let len = out.len() as u32;
                        let one_line = !out.contains('\n');
                        host.edit(Edit::Insert {
                            range,
                            text: out,
                            marks,
                            by: InsertBy::Rewrite,
                        });
                        if let Some(link) = link.filter(|_| one_line) {
                            let end = Point {
                                block: pa.block,
                                offset: pa.offset + len,
                            };
                            if let Some(range) = host.doc().range(pa, end) {
                                host.edit(Edit::SetLink {
                                    range,
                                    link: Some(link),
                                });
                            }
                        }
                    }
                }
            }
        }
        host.release();
        let Some(number) = last_changed else {
            self.message = Some(format!("Pattern not found: {typed}"));
            self.failed = true;
            let at = flat.point(flat.line_start(first));
            self.place_caret(host, at);
            return;
        };
        let flat = self.flat(host);
        let line = flat.line_at(number);
        self.place(host, &flat, flat.first_blank_free(line));
        if made > 1 {
            self.message = Some(match changed {
                1 => format!("{made} substitutions on 1 line"),
                lines => format!("{made} substitutions on {lines} lines"),
            });
        }
    }

    /// The first and last lines of a range, by their starts.
    fn ex_lines(&self, flat: &Flat, cursor: usize, range: &ex::Range) -> Option<(usize, usize)> {
        let addr = |addr: &Addr| -> Option<usize> {
            Some(match addr {
                Addr::Here => flat.line_start(cursor),
                Addr::Last => flat.last_line(),
                Addr::Line(n) => flat.line_at(n.saturating_sub(1)),
                Addr::Mark(name) => flat.line_start(self.mark_at(flat, *name)?),
            })
        };
        match range {
            ex::Range::Here => Some((flat.line_start(cursor), flat.line_start(cursor))),
            ex::Range::All => Some((0, flat.last_line())),
            ex::Range::Lines(a, b) => {
                let (a, b) = (addr(a)?, addr(b)?);
                Some((a.min(b), a.max(b)))
            }
        }
    }

    /// Where mark `name` is: `a` to `z` as `m` set them, `` ` `` and `'`
    /// where the last jump left from, and `<` and `>` the last Visual
    /// selection's start and end.
    pub(super) fn mark_at(&self, flat: &Flat, name: char) -> Option<usize> {
        let point = match name {
            '`' | '\'' => self.jumped?,
            '<' | '>' => {
                let (a, b, _) = self.last_visual?;
                let (a, b) = (flat.at(a)?, flat.at(b)?);
                return Some(match name {
                    '<' => a.min(b),
                    _ => a.max(b),
                });
            }
            name => *self.marks.get(&name)?,
        };
        flat.at(point)
    }

    /// The screen's first and last lines, by their starts. A row above the
    /// page's blocks, as a hidden title, counts as its first line.
    pub(super) fn screen_lines(&self, host: &mut impl Host, flat: &Flat) -> Option<(usize, usize)> {
        let (top, bottom) = host.screen()?;
        let top = flat.at(top).map_or(0, |at| flat.line_start(at));
        let bottom = flat
            .at(bottom)
            .map_or(flat.last_line(), |at| flat.line_start(at));
        Some((top.min(bottom), top.max(bottom)))
    }

    /// Insert's `Ctrl+W`: the word before the caret goes, and the blanks
    /// after it. At a line's start it joins the line before, as
    /// `Backspace` does.
    pub(super) fn delete_word_back(&mut self, host: &mut impl Host) {
        let flat = self.flat(host);
        let Some(head) = host.selection().and_then(|s| flat.at(s.head)) else {
            return;
        };
        let start = flat.line_start(head);
        if head == start {
            host.pass(Key::Backspace);
            return;
        }
        let mut at = head;
        while at > start && flat.class(flat.prev(at), false) == Class::Blank {
            at = flat.prev(at);
        }
        if at > start {
            let class = flat.class(flat.prev(at), false);
            while at > start && flat.class(flat.prev(at), false) == class {
                at = flat.prev(at);
            }
        }
        delete_chars(host, &flat, at, head);
    }

    // Visual block.

    /// `Ctrl+V`: starts a block, turns Visual into one, or ends it.
    pub(super) fn start_block(&mut self, host: &mut impl Host, flat: &Flat, cursor: usize) {
        match self.mode {
            Mode::Visual { .. } if self.block => {
                self.leave_visual(host);
                return;
            }
            Mode::Visual { .. } => {}
            _ => {
                let at = flat.point(cursor);
                self.visual = Some((at, at));
            }
        }
        self.mode = Mode::Visual { line: false };
        self.block = true;
        self.block_end = false;
        self.show_visual(host, flat);
    }

    /// The block's first and last lines, by their starts, and its first and
    /// last columns, in characters.
    fn block_cols(&self, flat: &Flat) -> Option<(usize, usize, usize, usize)> {
        let (anchor, cursor) = self.visual?;
        let (anchor, cursor) = (flat.at(anchor)?, flat.at(cursor)?);
        let (a, b) = (col_of(flat, anchor), col_of(flat, cursor));
        Some((
            flat.line_start(anchor.min(cursor)),
            flat.line_start(anchor.max(cursor)),
            a.min(b),
            a.max(b),
        ))
    }

    /// Each line of the block, by its start, and the characters the block
    /// takes of it, empty for a line too short to reach it.
    pub(super) fn block_ranges(&self, flat: &Flat) -> Vec<(usize, usize, usize)> {
        let Some((first, last, c1, c2)) = self.block_cols(flat) else {
            return vec![];
        };
        let mut out = vec![];
        let mut line = first;
        loop {
            let end = flat.line_end(line);
            let (a, _) = at_col(flat, line, c1);
            let b = match self.block_end {
                true => end,
                false => match at_col(flat, line, c2) {
                    (b, true) => flat.next(b).min(end),
                    _ => end,
                },
            };
            out.push((line, a, b.max(a)));
            let next = flat.line_by(line, 1);
            if line >= last || next == line {
                break;
            }
            line = next;
        }
        out
    }

    /// Whether the block's lines are all text: none in a table or a card.
    pub(super) fn block_fits(
        &self,
        host: &impl Host,
        flat: &Flat,
        anchor: usize,
        cursor: usize,
    ) -> bool {
        let (from, to) = (
            flat.line_start(anchor.min(cursor)),
            flat.line_end(anchor.max(cursor)),
        );
        flat.spans
            .iter()
            .filter(|span| span.at <= to && span.end() >= from)
            .all(|span| {
                host.doc().block(span.block).is_none_or(|block| {
                    let kind = block.kind();
                    !kind.is_table() && kind != BlockKind::Card
                })
            })
    }

    /// An operator on a block: `d`, `x`, `y`, and `c` take its columns
    /// from every line, and `D`, `X`, `Y`, and `C` each line's rest.
    pub(super) fn block_op(
        &mut self,
        host: &mut impl Host,
        flat: &Flat,
        op: Op,
        to_end: bool,
        command: Command,
    ) {
        if to_end {
            self.block_end = true;
        }
        let ranges = self.block_ranges(flat);
        let Some((first, last, c1, _)) = self.block_cols(flat) else {
            return;
        };
        let top_left = top_left(&ranges);
        self.end_visual();
        self.yanking = op == Op::Yank;
        match op {
            Op::Indent { out } => self.indent(host, flat, first, last, out),
            Op::Case(case) => {
                let spans: Vec<(usize, usize)> = ranges.iter().map(|(_, a, b)| (*a, *b)).collect();
                self.rewrite_all(host, flat, &spans, |text| case.apply(text));
                let flat = self.flat(host);
                self.place(host, &flat, top_left.min(flat.len()));
            }
            Op::Yank | Op::Delete | Op::Change => {
                let text = ranges
                    .iter()
                    .map(|(_, a, b)| &flat.text[*a..*b])
                    .collect::<Vec<_>>()
                    .join("\n");
                self.store(
                    host,
                    Yank {
                        text,
                        lines: false,
                        fragment: None,
                        block: true,
                    },
                );
                if op == Op::Yank {
                    self.place(host, flat, top_left);
                    return;
                }
                let lines = ranges
                    .iter()
                    .skip(1)
                    .map(|(line, _, _)| line_number(flat, *line))
                    .collect();
                host.hold();
                for (_, a, b) in ranges.iter().rev() {
                    delete_chars(host, flat, *a, *b);
                }
                let after = self.flat(host);
                let at = after.point(top_left.min(after.len()));
                match op {
                    Op::Change => {
                        self.begin_insert(host, at, command, None);
                        if let Some(typing) = &mut self.typing {
                            typing.block = Some(BlockTyping {
                                lines,
                                col: c1,
                                pad: false,
                                at_end: false,
                            });
                        }
                    }
                    _ => {
                        host.release();
                        self.place_caret(host, at);
                    }
                }
            }
        }
    }

    /// A block's `I` and `A`: Insert before or after the block on its
    /// first line, and on `Esc` the same typing on the others.
    pub(super) fn block_insert(
        &mut self,
        host: &mut impl Host,
        flat: &Flat,
        after: bool,
        command: Command,
    ) {
        let ranges = self.block_ranges(flat);
        let Some((first, _, c1, c2)) = self.block_cols(flat) else {
            return;
        };
        let at_end = after && self.block_end;
        let col = match after {
            true => c2 + 1,
            false => c1,
        };
        let lines = ranges
            .iter()
            .skip(1)
            .filter(|(line, _, _)| after || at_col(flat, *line, col).1)
            .map(|(line, _, _)| line_number(flat, *line))
            .collect();
        self.end_visual();
        host.hold();
        let len = col_of(flat, flat.line_end(first));
        let at = match (at_end, len >= col) {
            (true, _) => flat.line_end(first),
            (false, true) => at_col(flat, first, col).0,
            (false, false) => {
                let end = flat.line_end(first);
                insert_at(host, flat, end, " ".repeat(col - len));
                end + (col - len)
            }
        };
        let flat = self.flat(host);
        self.begin_insert(host, flat.point(at.min(flat.len())), command, None);
        if let Some(typing) = &mut self.typing {
            typing.block = Some(BlockTyping {
                lines,
                col,
                pad: after,
                at_end,
            });
        }
    }

    /// What `I`, `A`, or `c` typed on a block's first line, on its others,
    /// inside the hold Insert keeps.
    pub(super) fn type_on_lines(&mut self, host: &mut impl Host, block: &BlockTyping, text: &str) {
        for &n in block.lines.iter().rev() {
            let flat = self.flat(host);
            let line = flat.line_at(n);
            if line_number(&flat, line) != n {
                continue;
            }
            let len = col_of(&flat, flat.line_end(line));
            let (at, typed) = match (block.at_end, len >= block.col) {
                (true, _) => (flat.line_end(line), text.to_owned()),
                (false, true) => (at_col(&flat, line, block.col).0, text.to_owned()),
                (false, false) if block.pad => (
                    flat.line_end(line),
                    format!("{}{text}", " ".repeat(block.col - len)),
                ),
                (false, false) => continue,
            };
            insert_at(host, &flat, at, typed);
        }
    }

    /// Puts a block's lines on the lines from the cursor's down, each at
    /// the column after the cursor, or at it for `P`. Lines past the page's
    /// end are added.
    pub(super) fn put_block(
        &mut self,
        host: &mut impl Host,
        flat: &Flat,
        cursor: usize,
        before: bool,
        n: usize,
        text: &str,
    ) {
        let pieces: Vec<String> = text.split('\n').map(|piece| piece.repeat(n)).collect();
        let col = col_of(flat, cursor) + usize::from(!before && !flat.is_empty_line(cursor));
        let first = line_number(flat, cursor);
        let count = flat.text.matches('\n').count() + 1;
        let extra: Vec<String> = pieces
            .iter()
            .enumerate()
            .filter(|(i, _)| first + i >= count)
            .map(|(_, piece)| format!("{}{piece}", " ".repeat(col)))
            .collect();
        if !extra.is_empty()
            && let Some(last) = flat.spans.last()
        {
            host.set_selection(Selection::caret(flat.point(flat.len())), false);
            host.edit(Edit::PutLines {
                at: last.block,
                below: true,
                lines: Fragment::plain(&extra.join("\n")),
            });
        }
        for (i, piece) in pieces.iter().enumerate().rev() {
            if first + i >= count || piece.is_empty() {
                continue;
            }
            let flat = self.flat(host);
            let line = flat.line_at(first + i);
            let len = col_of(&flat, flat.line_end(line));
            let (at, typed) = match len >= col {
                true => (at_col(&flat, line, col).0, piece.clone()),
                false => (
                    flat.line_end(line),
                    format!("{}{piece}", " ".repeat(col - len)),
                ),
            };
            insert_at(host, &flat, at, typed);
        }
        let flat = self.flat(host);
        let line = flat.line_at(first);
        self.place(host, &flat, at_col(&flat, line, col).0);
    }

    /// A put into a table: lines go in as rows of their own below the
    /// cursor's, or above it for `P`, and text with tabs and line breaks
    /// goes over the cells from the cursor's, as a paste there does.
    pub(super) fn put_in_table(
        &mut self,
        host: &mut impl Host,
        flat: &Flat,
        cursor: usize,
        before: bool,
        n: usize,
        yank: Yank,
    ) {
        let lines = yank.lines;
        let (at, text) = match yank.lines {
            true => {
                let body = yank.text.strip_suffix('\n').unwrap_or(&yank.text);
                let body = vec![body; n].join("\n");
                let rows = body.matches('\n').count() + 1;
                host.set_selection(Selection::caret(flat.point(cursor)), false);
                let mut first_row = None;
                for row in 0..rows {
                    let Some(at) = host.selection().map(|s| s.head) else {
                        return;
                    };
                    let op = match (before, row) {
                        (true, 0) => TableOp::RowAbove,
                        _ => TableOp::RowBelow,
                    };
                    if !host.edit(Edit::Table { at, op }) {
                        return;
                    }
                    first_row.get_or_insert(host.selection().map(|s| s.head));
                }
                let Some(Some(at)) = first_row else {
                    return;
                };
                (at, body)
            }
            false => {
                let at = match before || flat.is_empty_line(cursor) {
                    true => cursor,
                    false => flat.next(cursor),
                };
                (flat.point(at), yank.text.repeat(n))
            }
        };
        host.set_selection(Selection::caret(at), false);
        if let Some(range) = host.doc().range(at, at) {
            host.edit(Edit::Insert {
                range,
                text,
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            });
        }
        // Rows put leave the cursor at the first one's start, and text on
        // its last character.
        let flat = self.flat(host);
        let start = flat.at(at);
        let end = host.selection().and_then(|s| flat.at(s.head));
        if let (Some(start), Some(end)) = (start, end) {
            let spot = match lines {
                true => start,
                false => flat.prev(end).max(start),
            };
            self.place(host, &flat, spot);
        }
    }
}

/// Where a block starts: its first line's first column.
pub(super) fn top_left(ranges: &[(usize, usize, usize)]) -> usize {
    ranges.first().map_or(0, |(_, a, _)| *a)
}

/// A register's name after `"`, `q`, or `@`, or `None` for no register.
pub(super) fn register_name(c: char) -> Option<char> {
    (c.is_ascii_alphanumeric() || matches!(c, '"' | '+' | '*' | '_' | '/' | ':' | '.')).then_some(c)
}

pub(super) fn register(name: char) -> Option<Yank> {
    REGISTERS.with(|registers| registers.borrow().get(&name).cloned())
}

pub(super) fn set_register(name: char, yank: Yank) {
    REGISTERS.with(|registers| registers.borrow_mut().insert(name, yank));
}

/// The keys `@` plays for register `name`: what `q` recorded while the
/// register still holds the text it was recorded as, else the register's
/// text read as keys.
pub(super) fn macro_keys(name: char) -> Option<Vec<Key>> {
    let yank = register(name)?;
    let recorded = MACROS.with(|macros| {
        macros
            .borrow()
            .get(&name)
            .filter(|(text, _)| *text == yank.text)
            .map(|(_, keys)| keys.clone())
    });
    Some(recorded.unwrap_or_else(|| keys_of(&yank.text)))
}

/// What `q` recorded into register `name`: its text goes in the register,
/// as Vim's does, and the keys are kept beside it.
pub(super) fn record_macro(name: char, keys: Vec<Key>) {
    let text = text_of(&keys);
    set_register(name, Yank::plain(text.clone(), false));
    MACROS.with(|macros| macros.borrow_mut().insert(name, (text, keys)));
}

/// A register's text as the keys a macro plays: control characters are
/// the keys that type them, as Vim keeps keys in a register.
fn keys_of(text: &str) -> Vec<Key> {
    text.chars()
        .map(|c| match c {
            '\n' => Key::Enter,
            '\u{1b}' => Key::Esc,
            '\u{8}' => Key::Backspace,
            '\u{7f}' => Key::Delete,
            '\t' => Key::Tab,
            '\u{12}' => Key::CtrlR,
            '\u{4}' => Key::CtrlD,
            '\u{15}' => Key::CtrlU,
            '\u{6}' => Key::CtrlF,
            '\u{2}' => Key::CtrlB,
            '\u{16}' => Key::CtrlV,
            '\u{17}' => Key::CtrlW,
            c => Key::Char(c),
        })
        .collect()
}

/// Recorded keys as a register's text, `keys_of` backwards. The arrows and
/// `Shift+Tab` have no character, so the text leaves them out; the
/// recorded keys keep them.
fn text_of(keys: &[Key]) -> String {
    keys.iter()
        .filter_map(|key| {
            Some(match key {
                Key::Char(c) => *c,
                Key::Enter => '\n',
                Key::Esc => '\u{1b}',
                Key::Backspace => '\u{8}',
                Key::Delete => '\u{7f}',
                Key::Tab => '\t',
                Key::CtrlR => '\u{12}',
                Key::CtrlD => '\u{4}',
                Key::CtrlU => '\u{15}',
                Key::CtrlF => '\u{6}',
                Key::CtrlB => '\u{2}',
                Key::CtrlV => '\u{16}',
                Key::CtrlW => '\u{17}',
                Key::Left | Key::Right | Key::Up | Key::Down | Key::ShiftTab => return None,
            })
        })
        .collect()
}

/// Whether `cmd` moves by the screen's lines, so the host is asked where
/// they are first.
pub(super) fn uses_screen(cmd: Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Move(Motion::Screen(_)) | Cmd::Operate(_, Target::Motion(Motion::Screen(_)))
    )
}

/// Vim's jumps, which `''` goes back from.
pub(super) fn is_jump(motion: Motion) -> bool {
    matches!(
        motion,
        Motion::FirstLine
            | Motion::LastLine
            | Motion::Search { .. }
            | Motion::Star { .. }
            | Motion::Match
            | Motion::ParaBack
            | Motion::ParaNext
            | Motion::Screen(_)
            | Motion::Mark { .. }
    )
}

/// Deletes `a..b` of one line.
pub(super) fn delete_chars(host: &mut impl Host, flat: &Flat, a: usize, b: usize) -> bool {
    if a >= b {
        return false;
    }
    let (pa, pb) = (flat.point(a), flat.point(b));
    host.set_selection(Selection::caret(pa), false);
    let Some(range) = host.doc().range(pa, pb) else {
        return false;
    };
    host.edit(Edit::Delete {
        range,
        by: DeleteBy::Command,
    })
}

fn insert_at(host: &mut impl Host, flat: &Flat, at: usize, text: String) -> bool {
    let point = flat.point(at);
    host.set_selection(Selection::caret(point), false);
    let Some(range) = host.doc().range(point, point) else {
        return false;
    };
    let marks = host.doc().inherited_marks(point);
    host.edit(Edit::Insert {
        range,
        text,
        marks,
        by: InsertBy::Rewrite,
    })
}

/// The column `at` is in, in characters from its line's start.
fn col_of(flat: &Flat, at: usize) -> usize {
    flat.text[flat.line_start(at)..at].graphemes(true).count()
}

/// Where column `col` of the line at `line` is, or its end when it is
/// shorter, and whether the line has a character there.
fn at_col(flat: &Flat, line: usize, col: usize) -> (usize, bool) {
    let end = flat.line_end(line);
    let mut at = flat.line_start(line);
    for _ in 0..col {
        if at >= end {
            return (end, false);
        }
        at = flat.next(at);
    }
    (at, at < end)
}

/// The line's number, from 0 for the page's first.
fn line_number(flat: &Flat, at: usize) -> usize {
    flat.text[..flat.line_start(at)].matches('\n').count()
}

/// The bytes of the note's text, block by block, without building it.
fn text_size(doc: &Document) -> usize {
    doc.iter().map(|(block, _)| block.text().len()).sum()
}
