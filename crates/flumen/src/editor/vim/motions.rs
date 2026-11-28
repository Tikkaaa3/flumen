//! Vim's motions and text objects on the flat text: pure functions of
//! where the cursor is.

use super::engine::{Find, FindKind, How, Reach, Region};
use super::flat::{Class, Flat};

// Word motions, over graphemes. An empty line is a word of its own to
// `w` and `b`.

fn empty_line_at(flat: &Flat, at: usize) -> bool {
    flat.is_line_start(at) && (at == flat.len() || flat.text.as_bytes()[at] == b'\n')
}

pub(super) fn next_word(flat: &Flat, mut at: usize, big: bool) -> usize {
    let len = flat.len();
    if at >= len {
        return len;
    }
    let class = flat.class(at, big);
    if class != Class::Blank {
        while at < len && flat.class(at, big) == class {
            at = flat.next(at);
        }
    } else {
        at = flat.next(at);
    }
    while at < len && flat.class(at, big) == Class::Blank {
        if empty_line_at(flat, at) {
            return at;
        }
        at = flat.next(at);
    }
    at
}

pub(super) fn prev_word(flat: &Flat, mut at: usize, big: bool) -> usize {
    if at == 0 {
        return 0;
    }
    at = flat.prev(at);
    while at > 0 && flat.class(at, big) == Class::Blank {
        if empty_line_at(flat, at) {
            return at;
        }
        at = flat.prev(at);
    }
    let class = flat.class(at, big);
    while at > 0 && flat.class(flat.prev(at), big) == class {
        at = flat.prev(at);
    }
    at
}

pub(super) fn word_end(flat: &Flat, mut at: usize, big: bool) -> usize {
    let len = flat.len();
    if at >= len {
        return flat.prev(len);
    }
    at = flat.next(at);
    while at < len && flat.class(at, big) == Class::Blank {
        at = flat.next(at);
    }
    if at >= len {
        return flat.prev(len);
    }
    let class = flat.class(at, big);
    while flat.next(at) < len && flat.class(flat.next(at), big) == class {
        at = flat.next(at);
    }
    at
}

pub(super) fn para_next(flat: &Flat, at: usize) -> usize {
    let mut line = flat.line_start(at);
    let last = flat.last_line();
    let step = |line: usize| match line == last {
        true => None,
        false => Some(flat.line_by(line, 1)),
    };
    let Some(mut next) = step(line) else {
        return flat.len();
    };
    while flat.is_empty_line(next) {
        line = next;
        match step(line) {
            Some(after) => next = after,
            None => return flat.len(),
        }
    }
    while !flat.is_empty_line(next) {
        match step(next) {
            Some(after) => next = after,
            None => return flat.len(),
        }
    }
    next
}

pub(super) fn para_back(flat: &Flat, at: usize) -> usize {
    let line = flat.line_start(at);
    if line == 0 {
        return 0;
    }
    let mut prev = flat.line_by(line, -1);
    while flat.is_empty_line(prev) {
        if prev == 0 {
            return 0;
        }
        prev = flat.line_by(prev, -1);
    }
    while !flat.is_empty_line(prev) {
        if prev == 0 {
            return 0;
        }
        prev = flat.line_by(prev, -1);
    }
    prev
}

/// `f`, `t`, `F`, and `T` on the cursor's line. `again` is `;` or `,`, where
/// `t` and `T` skip a match right beside the cursor.
pub(super) fn find_in_line(
    flat: &Flat,
    cursor: usize,
    find: Find,
    n: usize,
    again: bool,
) -> Option<Reach> {
    let (start, end) = (flat.line_start(cursor), flat.line_end(cursor));
    let ch = find.ch.to_string();
    match find.kind {
        FindKind::To | FindKind::Till => {
            let mut at = flat.next(cursor);
            if again && find.kind == FindKind::Till && at < end && flat.grapheme(at) == ch {
                at = flat.next(at);
            }
            let mut found = None;
            let mut left = n;
            while at < end {
                if flat.grapheme(at) == ch {
                    left -= 1;
                    if left == 0 {
                        found = Some(at);
                        break;
                    }
                }
                at = flat.next(at);
            }
            let found = found?;
            Some(Reach {
                at: match find.kind {
                    FindKind::Till => flat.prev(found),
                    _ => found,
                },
                how: How::Inclusive,
            })
        }
        FindKind::Back | FindKind::BackTill => {
            if cursor <= start {
                return None;
            }
            let mut at = flat.prev(cursor);
            if again && find.kind == FindKind::BackTill && at > start && flat.grapheme(at) == ch {
                at = flat.prev(at);
            }
            let mut left = n;
            loop {
                if flat.grapheme(at) == ch {
                    left -= 1;
                    if left == 0 {
                        let at = match find.kind {
                            FindKind::BackTill => flat.next(at),
                            _ => at,
                        };
                        return Some(Reach {
                            at,
                            how: How::Exclusive,
                        });
                    }
                }
                if at <= start {
                    return None;
                }
                at = flat.prev(at);
            }
        }
    }
}

// Text objects.

pub(super) fn word_object(flat: &Flat, cursor: usize, big: bool, around: bool) -> Option<Region> {
    let (start, end) = (flat.line_start(cursor), flat.line_end(cursor));
    if start == end {
        return None;
    }
    let cursor = cursor.min(flat.prev(end));
    let class = flat.class(cursor, big);
    let run = |from: usize, class: Class| {
        let mut a = from;
        while a > start && flat.class(flat.prev(a), big) == class {
            a = flat.prev(a);
        }
        let mut b = from;
        while b < end && flat.class(b, big) == class {
            b = flat.next(b);
        }
        (a, b)
    };
    let (a, b) = run(cursor, class);
    if !around {
        return Some(Region::Chars(a, b));
    }
    if class == Class::Blank {
        // Blanks and the word after them.
        if b >= end {
            return Some(Region::Chars(a, b));
        }
        let (_, word_end) = run(b, flat.class(b, big));
        return Some(Region::Chars(a, word_end));
    }
    // The word and the blanks after it, or else the blanks before it.
    if b < end && flat.class(b, big) == Class::Blank {
        let (_, blank_end) = run(b, Class::Blank);
        return Some(Region::Chars(a, blank_end));
    }
    if a > start && flat.class(flat.prev(a), big) == Class::Blank {
        let (blank_start, _) = run(flat.prev(a), Class::Blank);
        return Some(Region::Chars(blank_start, b));
    }
    Some(Region::Chars(a, b))
}

pub(super) fn quote_object(
    flat: &Flat,
    cursor: usize,
    quote: char,
    around: bool,
) -> Option<Region> {
    let (start, end) = (flat.line_start(cursor), flat.line_end(cursor));
    let line = &flat.text[start..end];
    let quotes: Vec<usize> = line
        .char_indices()
        .filter(|(_, c)| *c == quote)
        .map(|(at, _)| start + at)
        .collect();
    // On a quote, the line's quotes pair up from its start; between
    // them, the quotes on either side of the cursor are the pair.
    let pairs = || quotes.chunks_exact(2).map(|pair| (pair[0], pair[1]));
    let pair = match quotes.contains(&cursor) {
        true => pairs().find(|(open, close)| *open == cursor || *close == cursor),
        false => {
            let open = quotes.iter().rev().find(|at| **at < cursor);
            let close = quotes.iter().find(|at| **at > cursor);
            match (open, close) {
                (Some(open), Some(close)) => Some((*open, *close)),
                _ => pairs().find(|(open, _)| *open > cursor),
            }
        }
    }?;
    let (open, close) = pair;
    let len = quote.len_utf8();
    if !around {
        return Some(Region::Chars(open + len, close));
    }
    let after = close + len;
    let trailing =
        flat.text[after..end].len() - flat.text[after..end].trim_start_matches([' ', '\t']).len();
    if trailing > 0 {
        return Some(Region::Chars(open, after + trailing));
    }
    let before = &flat.text[start..open];
    let leading = before.len() - before.trim_end_matches([' ', '\t']).len();
    Some(Region::Chars(open - leading, after))
}

/// The bracket pair `open`/`close` that holds the cursor, the cursor's own
/// included: `i(`, `i[`, `i{`, and `i<`, across lines.
pub(super) fn bracket_object(
    flat: &Flat,
    cursor: usize,
    open: u8,
    close: u8,
    around: bool,
) -> Option<Region> {
    let bytes = flat.text.as_bytes();
    let start = enclosing_open(bytes, cursor.min(flat.len()), open, close)?;
    let end = matching_close(bytes, start, open, close)?;
    Some(match around {
        true => Region::Chars(start, end + 1),
        false => Region::Chars(start + 1, end),
    })
}

fn enclosing_open(bytes: &[u8], cursor: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = cursor;
    loop {
        match bytes.get(at) {
            Some(b) if *b == open && depth == 0 => return Some(at),
            Some(b) if *b == open => depth -= 1,
            Some(b) if *b == close && at != cursor => depth += 1,
            _ => {}
        }
        if at == 0 {
            return None;
        }
        at -= 1;
    }
}

fn matching_close(bytes: &[u8], open_at: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    for (n, b) in bytes.iter().enumerate().skip(open_at + 1) {
        match *b {
            b if b == open => depth += 1,
            b if b == close && depth == 0 => return Some(n),
            b if b == close => depth -= 1,
            _ => {}
        }
    }
    None
}

fn matching_open(bytes: &[u8], close_at: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    for n in (0..close_at).rev() {
        match bytes[n] {
            b if b == close => depth += 1,
            b if b == open && depth == 0 => return Some(n),
            b if b == open => depth -= 1,
            _ => {}
        }
    }
    None
}

/// `%`: the first bracket at or after the cursor on its line, and the one
/// that matches it.
pub(super) fn match_bracket(flat: &Flat, cursor: usize) -> Option<usize> {
    let bytes = flat.text.as_bytes();
    let end = flat.line_end(cursor);
    let pairs = [(b'(', b')'), (b'[', b']'), (b'{', b'}')];
    for at in cursor..end {
        for (open, close) in pairs {
            if bytes[at] == open {
                return matching_close(bytes, at, open, close);
            }
            if bytes[at] == close {
                return matching_open(bytes, at, open, close);
            }
        }
    }
    None
}

/// `ge` and `gE`: back to the end of the word before.
pub(super) fn word_end_back(flat: &Flat, at: usize, big: bool) -> usize {
    if at == 0 {
        return 0;
    }
    let mut at = at.min(flat.len());
    let class = flat.class(at, big);
    if class != Class::Blank {
        while at > 0 && flat.class(flat.prev(at), big) == class {
            at = flat.prev(at);
        }
    }
    if at == 0 {
        return 0;
    }
    at = flat.prev(at);
    while at > 0 && flat.class(at, big) == Class::Blank {
        if empty_line_at(flat, at) {
            return at;
        }
        at = flat.prev(at);
    }
    at
}

/// `g_`: the line's last character that isn't a space or a tab.
pub(super) fn last_blank_free(flat: &Flat, at: usize) -> usize {
    let (start, end) = (flat.line_start(at), flat.line_end(at));
    let kept = flat.text[start..end].trim_end_matches([' ', '\t']).len();
    match kept {
        0 => start,
        kept => flat.prev(start + kept),
    }
}

/// The word `*` and `#` look for: the one under the cursor, or the next
/// on its line.
pub(super) fn word_here(flat: &Flat, cursor: usize) -> Option<(usize, usize)> {
    let end = flat.line_end(cursor);
    let mut at = cursor;
    while at < end && flat.class(at, false) != Class::Word {
        at = flat.next(at);
    }
    if at >= end {
        return None;
    }
    let mut start = at;
    while start > flat.line_start(cursor) && flat.class(flat.prev(start), false) == Class::Word {
        start = flat.prev(start);
    }
    let mut stop = at;
    while stop < end && flat.class(stop, false) == Class::Word {
        stop = flat.next(stop);
    }
    Some((start, stop))
}

/// Where a search for `text` finds its `n`th match from `from`, wrapping
/// round the page as Vim does. Lowercase text matches either case.
pub(super) fn search(
    flat: &Flat,
    from: usize,
    text: &str,
    whole: bool,
    back: bool,
    n: usize,
) -> Option<usize> {
    if text.is_empty() {
        return None;
    }
    let fold = !text.chars().any(char::is_uppercase);
    let (hay, needle) = match fold {
        true => (flat.text.to_ascii_lowercase(), text.to_ascii_lowercase()),
        false => (flat.text.clone(), text.to_owned()),
    };
    let word = |at: usize| flat.class(at, false) == Class::Word;
    let found: Vec<usize> = hay
        .match_indices(needle.as_str())
        .map(|(at, _)| at)
        .filter(|at| {
            let end = at + needle.len();
            !whole || ((*at == 0 || !word(flat.prev(*at))) && (end >= flat.len() || !word(end)))
        })
        .collect();
    if found.is_empty() {
        return None;
    }
    let mut at = from;
    for _ in 0..n {
        at = match back {
            false => *found.iter().find(|m| **m > at).unwrap_or(&found[0]),
            true => *found
                .iter()
                .rev()
                .find(|m| **m < at)
                .unwrap_or(&found[found.len() - 1]),
        };
    }
    Some(at)
}

pub(super) fn para_object(flat: &Flat, cursor: usize, around: bool) -> Region {
    let empty = flat.is_empty_line(cursor);
    let last = flat.last_line();
    let same = |line: usize| flat.is_empty_line(line) == empty;
    let mut first = flat.line_start(cursor);
    while first > 0 && same(flat.line_by(first, -1)) {
        first = flat.line_by(first, -1);
    }
    let mut end = flat.line_start(cursor);
    while end != last && same(flat.line_by(end, 1)) {
        end = flat.line_by(end, 1);
    }
    if !around {
        return Region::Lines(first, end);
    }
    // The blank lines after, or else the ones before.
    let other = |line: usize| flat.is_empty_line(line) != empty;
    if end != last && other(flat.line_by(end, 1)) {
        let mut after = flat.line_by(end, 1);
        while after != last && other(flat.line_by(after, 1)) {
            after = flat.line_by(after, 1);
        }
        return Region::Lines(first, after);
    }
    while first > 0 && other(flat.line_by(first, -1)) {
        first = flat.line_by(first, -1);
    }
    Region::Lines(first, end)
}
