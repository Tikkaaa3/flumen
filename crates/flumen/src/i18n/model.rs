//! Words the model crate names things by and the app shows: callout looks,
//! review grades, tag colours, page names and note orders. The model keeps them in
//! English; the app looks each up with `tr` where it shows one. Listing
//! them here puts them in the template, and the test below keeps the list
//! whole when the model gains a word.

use super::{tx, txc};

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the scanner reads the list; only the test uses it"
    )
)]
pub const MODEL_TEXTS: &[&str] = &[
    // Callout looks.
    txc("callout", "Note"),
    tx("Tip"),
    tx("Warning"),
    tx("Danger"),
    tx("Question"),
    // Review grades.
    tx("Again"),
    tx("Hard"),
    tx("Good"),
    tx("Easy"),
    // Tag colours.
    tx("Red"),
    tx("Orange"),
    tx("Yellow"),
    tx("Green"),
    tx("Teal"),
    tx("Blue"),
    tx("Purple"),
    tx("Pink"),
    // Pages.
    tx("Notes"),
    tx("Focus"),
    tx("Tasks"),
    // Note orders in the notes bar.
    tx("Last opened"),
    tx("Last changed"),
    tx("Created"),
    tx("Name"),
    tx("Clustered"),
    tx("Most linked"),
];

#[cfg(test)]
mod tests {
    use super::MODEL_TEXTS;
    use flumen_model::{CalloutLook, Grade, NoteSort, Page, TagColor};

    #[test]
    fn every_word_the_model_shows_is_listed() {
        let words = CalloutLook::ALL
            .iter()
            .map(|look| look.label())
            .chain(Grade::ALL.iter().map(|grade| grade.label()))
            .chain(TagColor::ALL.iter().map(|color| color.label()))
            .chain(Page::ALL.iter().map(|page| page.label()))
            .chain(NoteSort::ALL.iter().map(|sort| sort.label()));
        for word in words {
            assert!(
                MODEL_TEXTS.contains(&word),
                "the model shows \u{201c}{word}\u{201d}, which src/i18n/model.rs does not list"
            );
        }
    }
}
