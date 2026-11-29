//! A callout: a block with a title line and body lines, painted as a
//! tinted band with an icon. Its look is one of five. A Markdown file may
//! name it by other words (`[!success]`, `[!FAQ]`), which map onto the
//! five, and the word as written is kept so it goes back out as it came.

use crate::document::{BlockKind, Document};

/// The five ways a callout looks.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum CalloutLook {
    Note,
    Tip,
    Warning,
    Danger,
    Question,
}

impl CalloutLook {
    /// In the order the Callout menu lists them.
    pub const ALL: [CalloutLook; 5] = [
        CalloutLook::Note,
        CalloutLook::Tip,
        CalloutLook::Warning,
        CalloutLook::Danger,
        CalloutLook::Question,
    ];

    /// The stored word, which Markdown writes too.
    pub fn key(self) -> &'static str {
        match self {
            CalloutLook::Note => "note",
            CalloutLook::Tip => "tip",
            CalloutLook::Warning => "warning",
            CalloutLook::Danger => "danger",
            CalloutLook::Question => "question",
        }
    }

    /// The word a person reads, for a title left empty and the button.
    pub fn label(self) -> &'static str {
        match self {
            CalloutLook::Note => "Note",
            CalloutLook::Tip => "Tip",
            CalloutLook::Warning => "Warning",
            CalloutLook::Danger => "Danger",
            CalloutLook::Question => "Question",
        }
    }

    pub fn from_key(key: &str) -> Option<CalloutLook> {
        CalloutLook::ALL.into_iter().find(|look| look.key() == key)
    }

    /// The look a Markdown callout type takes, in any case. A type no look
    /// knows reads as a note.
    pub fn of_type(name: &str) -> CalloutLook {
        match name.to_ascii_lowercase().as_str() {
            "tip" | "hint" | "important" | "success" | "check" | "done" => CalloutLook::Tip,
            "warning" | "caution" | "attention" => CalloutLook::Warning,
            "danger" | "error" | "failure" | "fail" | "missing" | "bug" => CalloutLook::Danger,
            "question" | "help" | "faq" => CalloutLook::Question,
            _ => CalloutLook::Note,
        }
    }

    /// The look after this one, in the menu's order.
    pub fn next(self) -> CalloutLook {
        let at = CalloutLook::ALL
            .iter()
            .position(|look| *look == self)
            .unwrap_or(0);
        CalloutLook::ALL[(at + 1) % CalloutLook::ALL.len()]
    }
}

/// A callout type's word as a Markdown file wrote it, kept inside the kind
/// so it travels with every copy of the block. Letters, digits, `-`, and
/// `_`, at most `CalloutName::MAX` bytes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CalloutName {
    bytes: [u8; CalloutName::MAX],
    len: u8,
}

impl CalloutName {
    pub const MAX: usize = 22;

    /// The name, or `None` for a word that is empty, too long, or holds a
    /// character a callout type can't.
    pub fn new(name: &str) -> Option<CalloutName> {
        let fits = !name.is_empty()
            && name.len() <= CalloutName::MAX
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !fits {
            return None;
        }
        let mut bytes = [0; CalloutName::MAX];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Some(CalloutName {
            bytes,
            len: name.len() as u8,
        })
    }

    pub fn as_str(&self) -> &str {
        // Only ASCII goes in, so the bytes are always UTF-8.
        std::str::from_utf8(&self.bytes[..self.len as usize]).unwrap_or("note")
    }
}

impl std::fmt::Debug for CalloutName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}

/// What a callout block is besides its text: its look, whether its body is
/// folded away, and the type's word when a file wrote another than the
/// look's own.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Callout {
    pub look: CalloutLook,
    pub folded: bool,
    pub name: Option<CalloutName>,
}

impl Callout {
    /// An open callout made in Flumen, which writes its look.
    pub fn new(look: CalloutLook) -> Callout {
        Callout {
            look,
            folded: false,
            name: None,
        }
    }

    /// A callout as a Markdown type names it: its look, and the word kept
    /// when it isn't the look's own key.
    pub fn of_type(name: &str, folded: bool) -> Callout {
        let look = CalloutLook::of_type(name);
        Callout {
            look,
            folded,
            name: (name != look.key())
                .then(|| CalloutName::new(name))
                .flatten(),
        }
    }

    /// The type a Markdown file writes for it.
    pub fn type_name(&self) -> &str {
        self.name
            .as_ref()
            .map_or(self.look.key(), CalloutName::as_str)
    }

    /// The words shown for a title left empty: the type's own, capitalised.
    pub fn default_title(&self) -> String {
        match &self.name {
            None => self.look.label().to_owned(),
            Some(name) => {
                let lower = name.as_str().to_ascii_lowercase().replace(['-', '_'], " ");
                let mut chars = lower.chars();
                match chars.next() {
                    Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                    None => self.look.label().to_owned(),
                }
            }
        }
    }

    pub fn with_folded(self, folded: bool) -> Callout {
        Callout { folded, ..self }
    }
}

/// A callout's text split into its title and its body, as byte ranges. The
/// title runs to the first `'\n'`; the body is everything after it, and
/// `None` while there is no line break yet.
pub fn callout_parts(text: &str) -> (std::ops::Range<u32>, Option<std::ops::Range<u32>>) {
    let len = text.len() as u32;
    match text.find('\n') {
        Some(at) => (0..at as u32, Some(at as u32 + 1..len)),
        None => (0..len, None),
    }
}

/// A flashcard a note's callouts read as, by block index: a folded
/// question callout whose title ends in `?`, its body the answer; or a
/// paragraph, the question, followed by a folded callout titled Answer or
/// Solution, its body the answer. Code blocks may sit between the
/// paragraph and the answer: the question asks about them, and they stay
/// on the page above the card.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CalloutCard {
    /// The question callout, or the paragraph, which may be before code
    /// blocks that sit above the answer.
    pub question: usize,
    /// The answer callout after a paragraph; `None` for a question callout.
    pub answer: Option<usize>,
}

/// The callouts in `blocks` that read as flashcards, each with a body. The
/// blocks are a note's in order, each with its kind, its text, and the
/// box it is in, so a paragraph and a callout in two boxes never pair.
pub fn callout_cards<'a, B: PartialEq>(
    blocks: impl IntoIterator<Item = (BlockKind, &'a str, B)>,
) -> Vec<CalloutCard> {
    let blocks: Vec<(BlockKind, &str, B)> = blocks.into_iter().collect();
    let folded = |kind: BlockKind, text: &'a str| -> Option<(Callout, &'a str)> {
        let callout = kind.callout().filter(|callout| callout.folded)?;
        let (title, body) = callout_parts(text);
        (!text[body?.start as usize..].trim().is_empty()).then_some(())?;
        Some((
            callout,
            text[title.start as usize..title.end as usize].trim(),
        ))
    };
    let mut found = vec![];
    for (ix, (kind, text, _)) in blocks.iter().enumerate() {
        let Some((callout, title)) = folded(*kind, text) else {
            continue;
        };
        if callout.look == CalloutLook::Question && title.ends_with('?') {
            found.push(CalloutCard {
                question: ix,
                answer: None,
            });
            continue;
        }
        let answer = title.trim_end_matches(':').trim().to_ascii_lowercase();
        // The question is the paragraph right before the answer, or the
        // nearest one before the code blocks that sit between them.
        let holder = &blocks[ix].2;
        let before = (0..ix)
            .rev()
            .find(|&before| !(blocks[before].0.is_code() && blocks[before].2 == *holder));
        if matches!(answer.as_str(), "answer" | "solution")
            && let Some(before) = before
            && blocks[before].0 == BlockKind::Paragraph
            && !blocks[before].1.trim().is_empty()
            && blocks[before].2 == *holder
        {
            found.push(CalloutCard {
                question: before,
                answer: Some(ix),
            });
        }
    }
    found
}

/// The flashcards `doc`'s callouts read as, by block index.
pub fn callout_cards_of(doc: &Document) -> Vec<CalloutCard> {
    callout_cards(
        doc.iter()
            .map(|(block, _)| (block.kind(), block.text(), block.textbox())),
    )
}

/// How many flashcards Markdown's callouts read as, which opening a file
/// offers to make. The parse changes nothing.
pub fn parsed_callout_cards(blocks: &[crate::ParsedBlock]) -> usize {
    callout_cards(
        blocks
            .iter()
            .map(|block| (block.kind, block.text.as_str(), ())),
    )
    .len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_type_words_map_onto_the_five_and_keep_their_spelling() {
        let success = Callout::of_type("success", true);
        assert_eq!(success.look, CalloutLook::Tip);
        assert_eq!(success.type_name(), "success");
        assert!(success.folded);
        let note = Callout::of_type("note", false);
        assert_eq!(note.name, None, "the look's own word needs no name");
        assert_eq!(Callout::of_type("NOTE", false).type_name(), "NOTE");
        assert_eq!(Callout::of_type("FAQ", false).look, CalloutLook::Question);
        assert_eq!(Callout::of_type("bug", false).look, CalloutLook::Danger);
        assert_eq!(
            Callout::of_type("custom-thing", false).look,
            CalloutLook::Note
        );
        assert_eq!(
            Callout::of_type("custom-thing", false).default_title(),
            "Custom thing"
        );
        let long = "a".repeat(CalloutName::MAX + 1);
        assert_eq!(Callout::of_type(&long, false).type_name(), "note");
        assert_eq!(CalloutLook::Question.next(), CalloutLook::Note);
    }

    #[test]
    fn parts_split_at_the_first_line_break() {
        assert_eq!(callout_parts("Title"), (0..5, None));
        assert_eq!(callout_parts("T\nb\nc"), (0..1, Some(2..5)));
        assert_eq!(callout_parts("T\n"), (0..1, Some(2..2)));
    }
}
