use flumen_model::{
    BlockKind, Edit, HeadingLevel, InsertBy, Library, Mark, MarkSet, Persist, Point, Selection,
    SpaceId, TextRange, Timestamp,
};

const P: BlockKind = BlockKind::Paragraph;
const BULLET: BlockKind = BlockKind::Bulleted;
const NUMBER: BlockKind = BlockKind::Numbered;
const TODO: BlockKind = BlockKind::Check { done: false };

/// One page's worth of blocks, ten per page.
const KINDS: [BlockKind; 20] = [
    BlockKind::Heading(HeadingLevel::One),
    P,
    P,
    BULLET,
    BULLET,
    BULLET,
    P,
    NUMBER,
    NUMBER,
    NUMBER,
    BlockKind::Heading(HeadingLevel::Two),
    P,
    TODO,
    BlockKind::Check { done: true },
    TODO,
    P,
    BlockKind::Code(flumen_model::CodeLang::Plain),
    BlockKind::Heading(HeadingLevel::Three),
    P,
    P,
];

const WORDS: &[&str] = &[
    "the",
    "quiet",
    "page",
    "holds",
    "notes",
    "and",
    "café",
    "naïve",
    "über",
    "señor",
    "Ålesund",
    "漢字",
    "日本語",
    "中文",
    "😀",
    "🎉",
    "writing",
    "margin",
    "ink",
    "plan",
    "draft",
    "week",
    "ideas",
    "focus",
    "paper",
    "a",
    "line",
    "of",
    "thought",
];

const CODE: &[&str] = &[
    "let total = items.iter().map(|item| item.price).sum();",
    "for page in document.pages() { render(page); }",
    "if caret.offset == 0 { return None; }",
    "println!(\"saved {} blocks\", count);",
    "fn main() { run(); }",
];

/// Text of about `chars` characters, ending at a word.
pub fn sentence(rng: &mut fastrand::Rng, chars: usize) -> String {
    let mut words = vec![];
    let mut count = 0;
    while count < chars {
        let word = WORDS[rng.usize(0..WORDS.len())];
        count += word.chars().count() + 1;
        words.push(word);
    }
    words.join(" ")
}

struct Writer<'a, P: Persist> {
    library: &'a mut Library<P>,
    space: SpaceId,
    clock: i64,
}

impl<P: Persist> Writer<'_, P> {
    fn end(&self) -> Point {
        self.library
            .document(self.space)
            .unwrap()
            .end()
            .expect("a Pages document holds a block")
    }

    fn apply(
        &mut self,
        from: Point,
        to: Point,
        edit: impl FnOnce(flumen_model::TextRange) -> Edit,
    ) {
        let range = self
            .library
            .document(self.space)
            .unwrap()
            .range(from, to)
            .unwrap();
        self.clock += 1;
        let at = Selection {
            anchor: from,
            head: to,
        };
        self.library
            .edit(
                self.space,
                at.into(),
                edit(range),
                Timestamp::from_millis(self.clock),
            )
            .expect("each step changes the document");
    }
}

/// Writes about `pages` pages into an empty document through
/// `Library::edit`, the way Enter, paste, and formatting would: every block
/// kind, every mark, accented text, CJK, and emoji. The same input always
/// writes the same text.
/// The edit that turns the block where `range` starts from `current` into
/// `kind`. `SetKind` leaves a checklist line a checklist as it is, so
/// checking or unchecking one is `ToggleDone`, as a click on its box is.
pub fn kind_edit(current: BlockKind, kind: BlockKind, range: TextRange) -> Edit {
    match (current, kind) {
        (BlockKind::Check { .. }, BlockKind::Check { .. }) => Edit::ToggleDone {
            block: range.start().block,
        },
        _ => Edit::SetKind { range, kind },
    }
}

pub fn write_document<P: Persist>(library: &mut Library<P>, space: SpaceId, pages: usize) {
    let mut rng = fastrand::Rng::with_seed(20);
    let mut writer = Writer {
        library,
        space,
        clock: 1_000_000,
    };
    for n in 0..pages * 10 {
        let kind = KINDS[n % KINDS.len()];
        if n > 0 {
            let enters = if KINDS[(n - 1) % KINDS.len()].is_code() {
                2
            } else {
                1
            };
            for _ in 0..enters {
                let end = writer.end();
                writer.apply(end, end, |range| Edit::Break { range });
            }
        }
        let start = writer.end();
        let current = writer
            .library
            .document(space)
            .unwrap()
            .block(start.block)
            .unwrap()
            .kind();
        if kind != current {
            writer.apply(start, start, |range| kind_edit(current, kind, range));
        }
        let text = if kind.is_code() {
            (0..5)
                .map(|_| CODE[rng.usize(0..CODE.len())])
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            sentence(&mut rng, 311)
        };
        writer.apply(start, start, |range| Edit::Insert {
            range,
            text,
            marks: MarkSet::EMPTY,
            by: InsertBy::Paste,
        });
        if kind.is_code() {
            continue;
        }
        let end = writer.end();
        let boundaries: Vec<u32> = writer
            .library
            .document(space)
            .unwrap()
            .block(end.block)
            .unwrap()
            .text()
            .char_indices()
            .map(|(i, _)| i as u32)
            .collect();
        // The marks the sample was made with, so seeded text stays as it was.
        for mark in [Mark::Bold, Mark::Italic, Mark::Code] {
            let a = boundaries[rng.usize(0..boundaries.len() / 2)];
            let b = boundaries[rng.usize(boundaries.len() / 2..boundaries.len())];
            let (from, to) = (Point { offset: a, ..end }, Point { offset: b, ..end });
            writer.apply(from, to, |range| Edit::ToggleMark { range, mark });
        }
    }
}
