//! The companion bar's rules, apart from drawing: which quick type a line
//! typed turns into, which pasted lines are cards, what `Enter` does in
//! each type, the `/` menu's filter, and what a capture saves.

use crate::i18n::{tr, trc, tx};
use flumen_model::{Day, Quick, QuickTo, SpaceId};

/// What the bar is capturing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Note,
    Card,
    Task,
    Checklist,
    List,
    Code,
}

impl Kind {
    /// In the order the `/` menu lists them.
    pub const ALL: [Kind; 6] = [
        Kind::Note,
        Kind::Card,
        Kind::Task,
        Kind::Checklist,
        Kind::List,
        Kind::Code,
    ];

    /// The name a report and a probe use.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Note => "note",
            Kind::Card => "card",
            Kind::Task => "task",
            Kind::Checklist => "checklist",
            Kind::List => "list",
            Kind::Code => "code",
        }
    }

    /// Its row in the `/` menu.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Note => tr("Note"),
            Kind::Card => tr("Flashcard"),
            Kind::Task => tr("Task"),
            Kind::Checklist => tr("Checklist"),
            Kind::List => tr("List"),
            Kind::Code => tr("Code"),
        }
    }

    /// The type's chip in the bar. A plain note has none.
    pub fn chip(self) -> &'static str {
        match self {
            Kind::Note => "",
            Kind::Card => trc("flashcard", "Card"),
            Kind::Task => tr("Task"),
            Kind::Checklist => tr("Checklist"),
            Kind::List => tr("List"),
            Kind::Code => tr("Code"),
        }
    }

    /// What typed at the start of a plain note makes this type, as the
    /// editor's own shortcuts do.
    pub fn shortcut(self) -> &'static str {
        match self {
            Kind::Note => "",
            Kind::Card => "q ?? a",
            Kind::Task => "/task",
            Kind::Checklist => "[ ]",
            Kind::List => "-",
            Kind::Code => "```",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Kind::Note => tx("Capture a thought\u{2026}"),
            Kind::Card => tx("Question"),
            Kind::Task => tx("What needs doing?"),
            Kind::Checklist | Kind::List => tx("First item"),
            Kind::Code => tx("Paste or type code"),
        }
    }
}

/// What a line typed into a plain note turns it into.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Typed {
    /// Still a plain note.
    Stays,
    /// Another type, holding what was typed after its shortcut.
    Becomes(Kind, String),
    /// A card: the question before `??`, and what was typed after it.
    Card(String, String),
    /// `/to ` asks for the list of notes the capture can go to, with what
    /// was typed after it kept as the note.
    To(String),
}

/// Reads a plain note's text as it is typed: `[ ] ` or `[] ` makes a
/// checklist, `- ` a list, three backticks code, `/task ` a task, `/to `
/// the list of notes to save to, and `question ?? ` a card. Only a text of
/// one line changes, so a pasted block is never taken apart.
pub fn typed(text: &str) -> Typed {
    if text.contains('\n') {
        return Typed::Stays;
    }
    if let Some(rest) = text.strip_prefix("/to ") {
        return Typed::To(rest.to_owned());
    }
    for (shortcut, kind) in [
        ("[ ] ", Kind::Checklist),
        ("[] ", Kind::Checklist),
        ("- ", Kind::List),
        ("```", Kind::Code),
        ("/task ", Kind::Task),
    ] {
        if let Some(rest) = text.strip_prefix(shortcut) {
            return Typed::Becomes(kind, rest.to_owned());
        }
    }
    match text.find("?? ") {
        Some(at) if !text[..at].trim().is_empty() => {
            Typed::Card(text[..at].trim().to_owned(), text[at + 3..].to_owned())
        }
        _ => Typed::Stays,
    }
}

/// A line `question ?? answer`, both sides holding text.
pub fn card_line(line: &str) -> Option<(String, String)> {
    let at = line.find("??")?;
    let (question, answer) = (line[..at].trim(), line[at + 2..].trim());
    (!question.is_empty() && !answer.is_empty()).then(|| (question.to_owned(), answer.to_owned()))
}

/// The cards in pasted text: one per line in the form `question ??
/// answer`. Lines without `??` are left out. `None` unless the text has
/// more than one line and at least two cards, so a note that mentions
/// `??` once stays a note.
#[cfg(test)]
fn pasted_cards(text: &str) -> Option<Vec<(String, String)>> {
    pasted(text).map(|pasted| pasted.cards)
}

/// Pasted text read as cards, and how many of its lines that hold text are
/// not cards, which making the cards would leave out.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Pasted {
    pub cards: Vec<(String, String)>,
    pub left_out: usize,
}

impl Pasted {
    /// What the bar's chip says: "4 cards", or "4 cards · 2 lines left out".
    pub fn label(&self) -> String {
        let n = self.cards.len();
        match self.left_out {
            0 => trn!("{count} card", "{count} cards", n),
            m => trn!(
                "{count} card \u{b7} {lines} left out",
                "{count} cards \u{b7} {lines} left out",
                n,
                lines = trn!("{count} line", "{count} lines", m)
            ),
        }
    }
}

/// As `pasted_cards`, with the count of lines left out.
pub fn pasted(text: &str) -> Option<Pasted> {
    if !text.contains('\n') {
        return None;
    }
    let mut cards = vec![];
    let mut left_out = 0;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        match card_line(line) {
            Some(card) => cards.push(card),
            None => left_out += 1,
        }
    }
    (cards.len() >= 2).then_some(Pasted { cards, left_out })
}

/// The text after a `/` typed at the start of an empty plain note, which
/// the `/` menu filters by. `None` when the menu isn't asked for.
pub fn slash_query(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('/')?;
    (!rest.contains(char::is_whitespace)).then_some(rest)
}

/// The types the `/` menu lists for `query`: those whose name or key
/// starts with it, ignoring case.
pub fn menu_items(query: &str) -> Vec<Kind> {
    let query = query.to_lowercase();
    Kind::ALL
        .into_iter()
        .filter(|kind| {
            kind.label().to_lowercase().starts_with(&query) || kind.key().starts_with(&query)
        })
        .collect()
}

/// Which `Enter` was pressed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Enter {
    Plain,
    Shift,
    Ctrl,
}

/// Which field of the bar has the caret.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Main,
    Question,
    Answer,
}

/// What an `Enter` does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    /// Save what the bar holds, and close it.
    Save,
    /// Save what the bar holds once its empty last line is gone.
    SaveWithoutLastLine,
    NewLine,
    /// From the question to the answer.
    ToAnswer,
    /// Back to the question, which the card still needs.
    ToQuestion,
    /// Save this card and start the next.
    SaveCard,
    Nothing,
}

/// The `Enter` rules. In a note and a task `Enter` saves and `Shift+Enter`
/// breaks the line, in a note only. In a checklist and a list `Enter` adds
/// an item, and on an empty last item saves. In code `Enter` is a new
/// line. In a card `Enter` on the question goes to the answer, and on the
/// answer saves the card. `Ctrl+Enter` saves in every type.
pub fn on_enter(kind: Kind, field: Field, text: &str, question: &str, key: Enter) -> Act {
    let blank = text.trim().is_empty();
    match (kind, field, key) {
        (Kind::Card, Field::Answer, Enter::Shift) => Act::NewLine,
        (Kind::Card, _, Enter::Shift) => Act::Nothing,
        (Kind::Card, _, Enter::Ctrl) => Act::Save,
        (Kind::Card, Field::Answer, Enter::Plain) if question.trim().is_empty() => Act::ToQuestion,
        (Kind::Card, Field::Answer, Enter::Plain) if blank => Act::Nothing,
        (Kind::Card, Field::Answer, Enter::Plain) => Act::SaveCard,
        (Kind::Card, _, Enter::Plain) if blank => Act::Nothing,
        (Kind::Card, _, Enter::Plain) => Act::ToAnswer,
        (_, _, Enter::Ctrl) => Act::Save,
        (Kind::Code, _, _) => Act::NewLine,
        (Kind::Task, _, Enter::Shift) => Act::Nothing,
        (Kind::Note, _, Enter::Shift) | (Kind::Checklist | Kind::List, _, Enter::Shift) => {
            Act::NewLine
        }
        (Kind::Checklist | Kind::List, _, Enter::Plain) => {
            let last_empty = text.rsplit('\n').next().is_none_or(|l| l.trim().is_empty());
            match (blank, last_empty) {
                (true, _) => Act::Nothing,
                (false, true) => Act::SaveWithoutLastLine,
                (false, false) => Act::NewLine,
            }
        }
        (Kind::Note | Kind::Task, _, Enter::Plain) => Act::Save,
    }
}

/// The items of a checklist or a list: each line that isn't blank.
pub fn items(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The task's date chip, with the day it counts from, fixed when the bar
/// opened or the chip was last picked, so a save just after midnight puts
/// "Tomorrow" where it was meant.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DueChip {
    pub due: Due,
    from: Day,
}

impl DueChip {
    pub fn new(today: Day) -> DueChip {
        DueChip {
            due: Due::Today,
            from: today,
        }
    }

    /// A click on the chip: the next choice, counted from `today`.
    pub fn pick(&mut self, today: Day) {
        self.due = self.due.next();
        self.from = today;
    }

    pub fn day(&self) -> Option<Day> {
        self.due.day(self.from)
    }
}

/// Where cards or a note go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dest {
    New,
    Note(SpaceId),
}

impl Dest {
    pub fn to(self) -> QuickTo {
        match self {
            Dest::New => QuickTo::NewNote,
            Dest::Note(id) => QuickTo::End(id),
        }
    }
}

/// Where a save from the bar went.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kept {
    /// Where the bar said: the note it named, or the new note it asked for.
    At(SpaceId),
    /// A new note, because the note the bar named was gone, in the Trash,
    /// or would not load.
    Elsewhere(SpaceId),
}

impl Kept {
    pub fn id(self) -> SpaceId {
        match self {
            Kept::At(id) | Kept::Elsewhere(id) => id,
        }
    }
}

/// Where the next cards go after a save to `to`: the note they went to
/// when that is where the bar said, as a new card note becomes the note
/// the run fills, and `to` unchanged when they had to go elsewhere, so the
/// person's card note is never given up for a fallback.
pub fn cards_after(to: Dest, kept: Option<Kept>) -> Dest {
    match kept {
        Some(Kept::At(id)) => Dest::Note(id),
        Some(Kept::Elsewhere(_)) | None => to,
    }
}

/// A task's date, as its chip cycles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Due {
    Today,
    Tomorrow,
    None,
}

impl Due {
    pub fn next(self) -> Due {
        match self {
            Due::Today => Due::Tomorrow,
            Due::Tomorrow => Due::None,
            Due::None => Due::Today,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Due::Today => tr("Today"),
            Due::Tomorrow => tr("Tomorrow"),
            Due::None => tr("No date"),
        }
    }

    /// `label` where it fills a place inside a sentence, as in "Due today.
    /// Change it".
    pub fn in_sentence(self) -> &'static str {
        match self {
            Due::Today => trc("inside a sentence", "Today"),
            Due::Tomorrow => trc("inside a sentence", "Tomorrow"),
            Due::None => tr("No date"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Due::Today => "today",
            Due::Tomorrow => "tomorrow",
            Due::None => "none",
        }
    }

    pub fn day(self, today: Day) -> Option<Day> {
        match self {
            Due::Today => Some(today),
            Due::Tomorrow => Some(today.plus(1)),
            Due::None => None,
        }
    }
}

/// What asked the bar to save.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Save {
    /// `Enter` or `Ctrl+Enter`: the person asked for what the bar shows,
    /// such as "4 cards".
    Enter,
    /// A click away, quitting, and every other close that keeps the text,
    /// which never asked to leave anything out. `Esc` keeps nothing.
    Close,
}

/// What the bar holds, saved as a note, a checklist, a list, code, or
/// cards. A task is not a `Quick` and is saved by `Library::add_task`.
/// A plain note of pasted cards saves the cards on `Enter`, leaving out
/// the lines that aren't cards as its chip says. Closed any other way it
/// saves the cards only when no line would be left out, and otherwise the
/// whole text as it was pasted, so nothing is lost.
pub fn quick_of(kind: Kind, text: &str, question: &str, answer: &str, by: Save) -> Option<Quick> {
    match kind {
        Kind::Note => Some(match pasted(text) {
            Some(pasted) if by == Save::Enter || pasted.left_out == 0 => Quick::Cards(pasted.cards),
            _ => Quick::Note(text.to_owned()),
        }),
        Kind::Checklist => Some(Quick::Checklist(items(text))),
        Kind::List => Some(Quick::List(items(text))),
        Kind::Code => Some(Quick::Code(text.to_owned())),
        Kind::Card => Some(Quick::Cards(vec![(question.to_owned(), answer.to_owned())])),
        Kind::Task => None,
    }
}

/// The `#word` tags typed in a capture, once each, first spelling kept. A
/// tag starts at a `#` at the start of the text or after a space or `(`, and
/// runs over letters, digits, `-`, `_` and `/`. It needs a letter, so `#1`
/// and a heading's `# ` are no tag, and one longer than a tag name can be is
/// left out.
pub fn hashtags(text: &str) -> Vec<String> {
    let mut tags: Vec<String> = vec![];
    let mut before = ' ';
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let starts = c == '#' && (before.is_whitespace() || before == '(');
        before = c;
        if !starts {
            continue;
        }
        let from = at + 1;
        let mut to = from;
        while let Some(&(i, c)) = chars.peek() {
            if !(c.is_alphanumeric() || matches!(c, '-' | '_' | '/')) {
                break;
            }
            to = i + c.len_utf8();
            before = c;
            chars.next();
        }
        let word = text[from..to].trim_end_matches(['-', '_', '/']);
        let fits = word.chars().count() <= flumen_model::TAG_NAME_MAX;
        if fits
            && word.chars().any(char::is_alphabetic)
            && !tags.iter().any(|t| t.to_lowercase() == word.to_lowercase())
        {
            tags.push(word.to_owned());
        }
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hashtag_typed_in_a_capture_is_a_tag_and_a_heading_or_number_is_not() {
        assert_eq!(
            hashtags("Call Ann #work about #Q3-plan."),
            ["work", "Q3-plan"]
        );
        assert_eq!(hashtags("#idea first, then #IDEA again"), ["idea"]);
        assert_eq!(hashtags("# Heading\n## Sub"), Vec::<String>::new());
        assert_eq!(
            hashtags("issue #12 and a#b and x.com/#frag"),
            Vec::<String>::new()
        );
        assert_eq!(hashtags("(#home) and #ödev_1/"), ["home", "ödev_1"]);
        assert_eq!(
            hashtags(&format!("#{}", "a".repeat(41))),
            Vec::<String>::new()
        );
    }

    #[test]
    fn the_editors_shortcuts_turn_a_plain_note_into_a_type() {
        let becomes = |kind, rest: &str| Typed::Becomes(kind, rest.to_owned());
        assert_eq!(typed("[ ] milk"), becomes(Kind::Checklist, "milk"));
        assert_eq!(typed("[] "), becomes(Kind::Checklist, ""));
        assert_eq!(typed("- eggs"), becomes(Kind::List, "eggs"));
        assert_eq!(typed("```"), becomes(Kind::Code, ""));
        assert_eq!(typed("```fn x"), becomes(Kind::Code, "fn x"));
        assert_eq!(typed("/task call Ann"), becomes(Kind::Task, "call Ann"));
        assert_eq!(typed("/to "), Typed::To(String::new()));
        assert_eq!(typed("/to milk"), Typed::To("milk".into()));
        assert_eq!(
            typed("Capital of France? ?? Pa"),
            Typed::Card("Capital of France?".into(), "Pa".into())
        );
        for stays in [
            "",
            "-eggs",
            "[x] done",
            "a ?? ",
            " ?? answer",
            "why??",
            "two\n- lines",
            "`` two ticks",
            "/tasks",
            "/to",
            "/today",
        ] {
            let got = typed(stays);
            let fine = got == Typed::Stays
                || matches!(&got, Typed::Card(q, _) if !q.is_empty() && stays.contains("?? "));
            assert!(fine, "{stays:?} gave {got:?}");
        }
        assert_eq!(typed("a ?? "), Typed::Card("a".into(), "".into()));
        assert_eq!(typed(" ?? answer"), Typed::Stays);
    }

    #[test]
    fn pasted_lines_with_question_and_answer_are_cards_and_others_are_left_out() {
        let text = "Which artery? ?? The right coronary\n\
                    Heart rate? ?? 60 to 100\n\
                    A heading without the mark\n\
                    ?? no question\n\
                    no answer ??\n\
                    First drug? ?? Adrenaline (IM)\n\
                    Vagus? ??Slows it";
        assert_eq!(
            pasted_cards(text),
            Some(vec![
                ("Which artery?".into(), "The right coronary".into()),
                ("Heart rate?".into(), "60 to 100".into()),
                ("First drug?".into(), "Adrenaline (IM)".into()),
                ("Vagus?".into(), "Slows it".into()),
            ])
        );
        assert_eq!(
            pasted_cards("one ?? card"),
            None,
            "one line is typed, not pasted"
        );
        assert_eq!(
            pasted_cards("Ideas\nwhat if ?? maybe"),
            None,
            "one card among notes stays a note"
        );
        assert_eq!(
            pasted_cards("a\r\nb ?? c\r\nd ?? e").map(|c| c.len()),
            Some(2)
        );
    }

    #[test]
    fn the_slash_menu_filters_by_name_and_key() {
        assert_eq!(slash_query("/"), Some(""));
        assert_eq!(slash_query("/che"), Some("che"));
        assert_eq!(slash_query("/task now"), None);
        assert_eq!(slash_query("x/"), None);
        assert_eq!(menu_items(""), Kind::ALL.to_vec());
        assert_eq!(
            menu_items("c"),
            vec![Kind::Card, Kind::Checklist, Kind::Code]
        );
        assert_eq!(menu_items("FLA"), vec![Kind::Card]);
        assert_eq!(menu_items("li"), vec![Kind::List]);
        assert!(menu_items("zz").is_empty());
    }

    #[test]
    fn enter_follows_each_types_rules() {
        use Act::*;
        use Enter::*;
        use Field::*;
        let cases = [
            (Kind::Note, Main, "a thought", Plain, Save),
            (Kind::Note, Main, "a thought", Shift, NewLine),
            (Kind::Note, Main, "a thought", Ctrl, Save),
            (Kind::Task, Main, "call Ann", Plain, Save),
            (Kind::Task, Main, "call Ann", Shift, Nothing),
            (Kind::Checklist, Main, "milk", Plain, NewLine),
            (Kind::Checklist, Main, "milk\n", Plain, SaveWithoutLastLine),
            (
                Kind::Checklist,
                Main,
                "milk\n  ",
                Plain,
                SaveWithoutLastLine,
            ),
            (Kind::Checklist, Main, "", Plain, Nothing),
            (Kind::Checklist, Main, "milk", Ctrl, Save),
            (Kind::List, Main, "a\nb", Plain, NewLine),
            (Kind::List, Main, "a\nb\n", Plain, SaveWithoutLastLine),
            (Kind::Code, Main, "fn x() {", Plain, NewLine),
            (Kind::Code, Main, "", Plain, NewLine),
            (Kind::Code, Main, "x", Ctrl, Save),
            (Kind::Card, Question, "Q", Plain, ToAnswer),
            (Kind::Card, Question, " ", Plain, Nothing),
            (Kind::Card, Question, "Q", Shift, Nothing),
            (Kind::Card, Question, "Q", Ctrl, Save),
        ];
        for (kind, field, text, key, want) in cases {
            assert_eq!(
                on_enter(kind, field, text, "", key),
                want,
                "{kind:?} {text:?} {key:?}"
            );
        }
        assert_eq!(on_enter(Kind::Card, Answer, "A", "Q", Plain), SaveCard);
        assert_eq!(on_enter(Kind::Card, Answer, "", "Q", Plain), Nothing);
        assert_eq!(on_enter(Kind::Card, Answer, "A", "", Plain), ToQuestion);
        assert_eq!(on_enter(Kind::Card, Answer, "A", "Q", Shift), NewLine);
        assert_eq!(on_enter(Kind::Card, Answer, "A", "Q", Ctrl), Save);
    }

    #[test]
    fn each_type_saves_as_its_own_quick_kind() {
        assert_eq!(
            quick_of(Kind::Checklist, "milk\n\n  eggs \n", "", "", Save::Close),
            Some(Quick::Checklist(vec!["milk".into(), "eggs".into()]))
        );
        assert_eq!(
            quick_of(Kind::List, "a\nb", "", "", Save::Close),
            Some(Quick::List(vec!["a".into(), "b".into()]))
        );
        assert_eq!(
            quick_of(Kind::Code, "  indented\n\tтаб", "", "", Save::Close),
            Some(Quick::Code("  indented\n\tтаб".into())),
            "code goes as typed"
        );
        assert_eq!(
            quick_of(Kind::Note, "a ?? b\nc ?? d\nskipped", "", "", Save::Enter),
            Some(Quick::Cards(vec![
                ("a".into(), "b".into()),
                ("c".into(), "d".into())
            ]))
        );
        assert_eq!(
            quick_of(Kind::Card, "", "Q", "", Save::Close),
            Some(Quick::Cards(vec![("Q".into(), "".into())])),
            "a half-typed card keeps its question"
        );
        assert_eq!(quick_of(Kind::Task, "x", "", "", Save::Enter), None);
    }

    #[test]
    fn pasted_lines_are_never_lost_without_the_person_seeing_it() {
        let mixed = "Heart\nWhich artery? ?? Right coronary\n  wrapped answer line\n\
                     Rate? ?? 60 to 100\n?? no question\nno answer ??\n\n";
        let pasted = pasted(mixed).unwrap();
        assert_eq!((pasted.cards.len(), pasted.left_out), (2, 4));
        assert_eq!(pasted.label(), "2 cards \u{b7} 4 lines left out");
        assert_eq!(
            quick_of(Kind::Note, mixed, "", "", Save::Close),
            Some(Quick::Note(mixed.to_owned())),
            "a click away keeps the whole paste as a note"
        );
        assert_eq!(
            quick_of(Kind::Note, mixed, "", "", Save::Enter),
            Some(Quick::Cards(pasted.cards.clone())),
            "Enter makes the cards the chip counted"
        );
        let clean = "a ?? b\n\nc ?? d\n";
        let all = super::pasted(clean).unwrap();
        assert_eq!((all.left_out, all.label()), (0, "2 cards".to_owned()));
        assert_eq!(
            quick_of(Kind::Note, clean, "", "", Save::Close),
            Some(Quick::Cards(all.cards)),
            "when every line is a card, closing makes the cards"
        );
        assert_eq!(
            super::pasted("a ?? b\nc ?? d\none more").unwrap().label(),
            "2 cards \u{b7} 1 line left out"
        );
    }

    #[test]
    fn tomorrow_counts_from_when_the_chip_was_picked() {
        let before = Day::from_civil(2026, 11, 21).unwrap();
        let mut chip = DueChip::new(before);
        assert_eq!(chip.day(), Some(before));
        chip.pick(before);
        assert_eq!(chip.due, Due::Tomorrow);
        // Saved after midnight, it is still the day after the pick.
        assert_eq!(chip.day(), Day::from_civil(2026, 11, 22));
        chip.pick(before.plus(1));
        assert_eq!(chip.day(), None);
        chip.pick(before.plus(1));
        assert_eq!(
            chip.day(),
            Some(before.plus(1)),
            "Today counts from the last pick"
        );
    }

    #[test]
    fn a_card_note_is_never_given_up_for_a_fallback() {
        let mine = SpaceId::from_bytes(&[1; 16]).unwrap();
        let fallback = SpaceId::from_bytes(&[2; 16]).unwrap();
        let made = SpaceId::from_bytes(&[3; 16]).unwrap();
        let note = Dest::Note(mine);
        assert_eq!(cards_after(note, Some(Kept::At(mine))), note);
        assert_eq!(
            cards_after(note, Some(Kept::Elsewhere(fallback))),
            note,
            "a card that had to go elsewhere leaves the card note as it was"
        );
        assert_eq!(cards_after(note, None), note);
        assert_eq!(
            cards_after(Dest::New, Some(Kept::At(made))),
            Dest::Note(made),
            "a new card note is the one the run fills next"
        );
    }

    #[test]
    fn the_task_chip_cycles_today_tomorrow_and_no_date() {
        let today = Day::from_civil(2026, 11, 21).unwrap();
        assert_eq!(Due::Today.next(), Due::Tomorrow);
        assert_eq!(Due::Tomorrow.next(), Due::None);
        assert_eq!(Due::None.next(), Due::Today);
        assert_eq!(Due::Tomorrow.day(today), Day::from_civil(2026, 11, 22));
        assert_eq!(Due::None.day(today), None);
    }
}
