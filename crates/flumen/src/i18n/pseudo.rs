//! The development pseudo-language: each text accented, about 40% longer
//! and in brackets, with its named places, line breaks and ellipses kept,
//! so a text that skips the catalog stands out in English and a control
//! that clips a longer word shows it.

/// `text` as the pseudo-language says it.
pub fn stretch(text: &str) -> String {
    let mut out = String::from("[");
    let mut letters = 0usize;
    let mut rest = text;
    while !rest.is_empty() {
        // A named place is kept whole.
        if rest.starts_with('{')
            && let Some(end) = rest.find('}')
            && rest[1..end]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            && end > 1
        {
            out.push_str(&rest[..=end]);
            rest = &rest[end + 1..];
            continue;
        }
        let c = rest.chars().next().unwrap_or(' ');
        rest = &rest[c.len_utf8()..];
        if c.is_ascii_alphabetic() {
            letters += 1;
        }
        out.push(accent(c));
    }
    let pad = (letters * 2).div_ceil(5).max(1);
    out.push(' ');
    out.extend(std::iter::repeat_n('~', pad));
    out.push(']');
    out
}

fn accent(c: char) -> char {
    match c {
        'a' => 'á',
        'b' => 'ƀ',
        'c' => 'ç',
        'd' => 'đ',
        'e' => 'é',
        'f' => 'ƒ',
        'g' => 'ĝ',
        'h' => 'ĥ',
        'i' => 'î',
        'j' => 'ĵ',
        'k' => 'ķ',
        'l' => 'ĺ',
        'n' => 'ñ',
        'o' => 'ö',
        'r' => 'ŕ',
        's' => 'š',
        't' => 'ţ',
        'u' => 'ü',
        'w' => 'ŵ',
        'y' => 'ý',
        'z' => 'ž',
        'A' => 'Å',
        'C' => 'Ç',
        'D' => 'Ð',
        'E' => 'É',
        'G' => 'Ĝ',
        'I' => 'Î',
        'L' => 'Ĺ',
        'N' => 'Ñ',
        'O' => 'Ö',
        'R' => 'Ŕ',
        'S' => 'Š',
        'T' => 'Ŧ',
        'U' => 'Ü',
        'Y' => 'Ý',
        'Z' => 'Ž',
        c => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pseudo_text_keeps_its_places_and_grows() {
        let text = stretch("{title}. Click to rename");
        assert!(text.starts_with("[{title}. Çĺîçķ ţö ŕéñámé"), "{text}");
        assert_eq!(super::super::places(&text), ["title"]);
        assert!(text.chars().count() as f32 >= "{title}. Click to rename".len() as f32 * 1.3);
        assert_eq!(stretch("Open…"), "[Öpéñ… ~~]");
    }
}
