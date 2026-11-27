//! Images on a flashcard. A card holds an image as a token in its text,
//! `![alt](image:<hash>)`, where a paste or a drop put it: in its question
//! line or anywhere in its answer. Writing in the card shows the token; its
//! face and Study show the image instead.

use std::ops::Range;

use crate::image::ImageHash;
use crate::marks::Marks;

const OPEN: &str = "![";
const TARGET: &str = "](image:";
const HEX_LEN: usize = 64;

/// The token a pasted or dropped image puts in a card's text.
pub fn image_token(hash: ImageHash) -> String {
    format!("![image](image:{})", hash.to_hex())
}

/// Each image token in `text`, by its byte range, with its image, in order.
/// An alt text holds no `]` and no line break.
pub fn image_tokens(text: &str) -> Vec<(Range<usize>, ImageHash)> {
    let mut found = vec![];
    let mut from = 0;
    while let Some(at) = text[from..].find(OPEN) {
        let start = from + at;
        from = start + OPEN.len();
        let Some(close) = text[from..].find(']') else {
            break;
        };
        let alt_end = from + close;
        if text[from..alt_end].contains('\n') || !text[alt_end..].starts_with(TARGET) {
            continue;
        }
        let hex = alt_end + TARGET.len();
        let end = hex + HEX_LEN;
        let hash = text.get(hex..end).and_then(ImageHash::parse);
        if let Some(hash) = hash.filter(|_| text[end..].starts_with(')')) {
            found.push((start..end + 1, hash));
            from = end + 1;
        }
    }
    found
}

/// A card's text as its face shows it, without its image tokens.
#[derive(Clone, PartialEq, Debug)]
pub struct CardDisplay {
    pub text: String,
    pub marks: Marks,
    /// For each byte offset of `text`, and its end, the offset in the
    /// card's own text, so a click on the face lands where it points.
    pub source: Vec<u32>,
    /// Each image, by the line of `text` it shows under, in order.
    pub images: Vec<(usize, ImageHash)>,
}

/// `text` with each image token taken out, with the space before it, or
/// `None` when it holds no image.
pub fn card_display(text: &str, marks: &Marks) -> Option<CardDisplay> {
    let tokens = image_tokens(text);
    if tokens.is_empty() {
        return None;
    }
    let cuts: Vec<Range<usize>> = tokens
        .iter()
        .map(|(range, _)| {
            let spaced = range.start > 0 && text.as_bytes()[range.start - 1] == b' ';
            (range.start - usize::from(spaced))..range.end
        })
        .collect();
    let mut shown = String::with_capacity(text.len());
    let mut source = Vec::with_capacity(text.len() + 1);
    let mut kept = 0;
    for cut in cuts
        .iter()
        .chain(std::iter::once(&(text.len()..text.len())))
    {
        let start = cut.start.max(kept);
        shown.push_str(&text[kept..start]);
        source.extend((kept..start).map(|at| at as u32));
        kept = cut.end.max(kept);
    }
    source.push(text.len() as u32);
    let mut marks = marks.clone();
    for cut in cuts.iter().rev() {
        marks.remove(cut.start as u32..cut.end as u32);
    }
    let images = tokens
        .iter()
        .map(|(range, hash)| (text[..range.start].matches('\n').count(), *hash))
        .collect();
    Some(CardDisplay {
        text: shown,
        marks,
        source,
        images,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(n: u8) -> ImageHash {
        ImageHash::from_bytes([n; 32])
    }

    #[test]
    fn tokens_are_found_anywhere_and_broken_ones_are_left_alone() {
        let a = image_token(hash(1));
        let b = image_token(hash(2));
        let text = format!("What is this? {a}\nIt is {b} and ![x](image:nothex)");
        let found = image_tokens(&text);
        assert_eq!(found.len(), 2);
        assert_eq!(&text[found[0].0.clone()], a);
        assert_eq!(found[1].1, hash(2));
        assert!(image_tokens("![a\n](image:00)").is_empty());
    }

    #[test]
    fn the_face_text_leaves_the_tokens_out_and_maps_back() {
        let a = image_token(hash(1));
        let text = format!("Q {a}\nA");
        let shown = card_display(&text, &Marks::plain(text.len() as u32)).unwrap();
        assert_eq!(shown.text, "Q\nA");
        assert_eq!(shown.images, vec![(0, hash(1))]);
        assert_eq!(shown.source[1] as usize, text.find('\n').unwrap());
        assert_eq!(*shown.source.last().unwrap() as usize, text.len());
        assert_eq!(shown.marks.runs().map(|(r, _)| r.end).max(), Some(3));
        assert_eq!(card_display("no image", &Marks::plain(8)), None);
    }
}
