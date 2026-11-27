//! Flashcards as the tools take them: `{question, answer}` or `{cloze}`
//! cards checked before any is added, and the same cloze check for the
//! `??` cards a call's Markdown holds.

use flumen_model::{BlockKind, ParsedBlock, TagColor, parse_inline_markdown};
use serde_json::Value;

/// One card of a `cards` op as a card block's text, or what is wrong with
/// it.
pub(super) fn parse_card(item: &Value) -> Result<(String, flumen_model::Marks), String> {
    let obj = item
        .as_object()
        .ok_or_else(|| "a card is an object: {question, answer} or {cloze}".to_owned())?;
    let field = |key: &str| obj.get(key).and_then(Value::as_str);
    match (field("cloze"), field("question"), field("answer")) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
            Err("give either cloze or question and answer, not both".into())
        }
        (Some(cloze), None, None) => {
            let (text, marks) = parse_inline_markdown(cloze);
            check_cloze(&text)?;
            Ok((text, marks))
        }
        (None, Some(question), answer) => {
            let answer = answer.unwrap_or("");
            if question.trim().is_empty() {
                return Err("the question is empty".into());
            }
            if question.contains("{{") || answer.contains("{{") {
                return Err(
                    "a Q&A card can't hold {{…}}; for a fill-in-the-blank card send {\"cloze\": \"The capital of France is {{c1::Paris}}\"} instead"
                        .into(),
                );
            }
            if answer.trim().is_empty() {
                return Err(
                    "the answer is empty; every Q&A card needs one (use cloze for a fill-in-the-blank card)"
                        .into(),
                );
            }
            Ok(build_qa_card(question, answer))
        }
        (None, None, Some(_)) => Err("an answer needs its question".into()),
        (None, None, None) => Err("a card needs {question, answer} or {cloze}".into()),
    }
}

/// Refuses cloze text without a valid span, or with a `{{` that isn't one
/// (empty, or not closed), which would show as literal braces.
pub(super) fn check_cloze(text: &str) -> Result<(), String> {
    const EXAMPLE: &str = "e.g. \"The capital of France is {{c1::Paris}}\"";
    if text.trim().is_empty() {
        return Err(format!("the cloze text is empty; {EXAMPLE}"));
    }
    let spans = flumen_model::parse_clozes(text);
    // A span that opens and never closes isn't "no span": say what's missing.
    let open_at = |from: usize| {
        text[from..]
            .find("{{")
            .map(|pos| from + pos)
            .filter(|pos| !text[*pos..].contains("}}"))
    };
    let unclosed = |pos: usize| {
        let bit: String = text[pos..].chars().take(30).collect();
        format!("{bit:?} has no closing }}}}; write each span as {{{{c1::answer}}}}")
    };
    if spans.is_empty() {
        if let Some(pos) = open_at(0) {
            return Err(unclosed(pos));
        }
        return Err(format!(
            "the cloze text has no {{{{c1::answer}}}} span; {EXAMPLE}"
        ));
    }
    if let Some(pos) = spans.last().and_then(|last| open_at(last.full.end)) {
        return Err(unclosed(pos));
    }
    // `{{c1:x}}` reads as a cloze of "c1:x", and `{{c1}}` as one of "c1";
    // both are almost always a typo.
    for span in &spans {
        let inner = text[span.full.start + 2..span.full.end - 2].trim();
        let number = inner.strip_prefix(['c', 'C']).and_then(|rest| {
            let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            let digits = &rest[..rest.len() - after.len()];
            (!digits.is_empty()).then_some((digits, after))
        });
        let bit: String = text[span.full.clone()].chars().take(30).collect();
        match number {
            Some((_, "")) => {
                return Err(format!(
                    "{bit:?} has no answer; write {{{{c1::answer}}}}, with the hidden words after the two colons"
                ));
            }
            Some((digits, _)) if digits.bytes().all(|b| b == b'0') => {
                return Err(format!(
                    "{bit:?} is numbered 0; cloze numbers start at 1, as in {{{{c1::answer}}}}"
                ));
            }
            Some((_, after)) if after.starts_with(':') && !after.starts_with("::") => {
                return Err(format!(
                    "{bit:?} has one colon after the number; write {{{{c1::answer}}}} with two"
                ));
            }
            _ => {}
        }
    }
    let mut rest = String::new();
    let mut at = 0;
    for span in &spans {
        rest.push_str(&text[at..span.full.start]);
        rest.push(' ');
        at = span.full.end;
    }
    rest.push_str(&text[at..]);
    if let Some(pos) = rest.find("{{").or_else(|| rest.find("}}")) {
        let bit: String = rest[pos..].chars().take(30).collect();
        return Err(format!(
            "{bit:?} isn't a cloze span (empty, or not closed); write each one as {{{{c1::answer}}}} or {{{{c1::answer::hint}}}}"
        ));
    }
    Ok(())
}

/// Builds a flashcard block directly from `{question, answer}` without
/// re-parsing through block-level Markdown, so multiline questions, blank lines,
/// or bulleted/headed answers are never dropped or truncated.
fn build_qa_card(question: &str, answer: &str) -> (String, flumen_model::Marks) {
    let (q_text, q_marks) = parse_inline_markdown(question);
    let mut full = q_text;
    let mut spans = q_marks.spans();
    let mut links = q_marks.links().to_vec();
    let norm_answer = answer.replace("\r\n", "\n").replace('\r', "\n");
    if !norm_answer.is_empty() {
        for line in norm_answer.split('\n') {
            full.push('\n');
            let base = full.len() as u32;
            let (a_text, a_marks) = parse_inline_markdown(line);
            full.push_str(&a_text);
            for span in a_marks.spans() {
                spans.push(flumen_model::MarkSpan {
                    start: base + span.start,
                    end: base + span.end,
                    mark: span.mark,
                });
            }
            links.extend(a_marks.links().iter().map(|link| flumen_model::LinkSpan {
                start: base + link.start,
                end: base + link.end,
                target: link.target.clone(),
            }));
        }
    }
    let marks = flumen_model::Marks::from_spans(&full, &spans)
        .and_then(|marks| marks.with_links(&full, links))
        .unwrap_or_else(|_| flumen_model::Marks::plain(full.len() as u32));
    (full, marks)
}

/// A card's `color`: a palette colour for its edge strip.
pub(super) fn card_color(raw: &str) -> Result<TagColor, String> {
    TagColor::from_key(&raw.trim().to_ascii_lowercase()).ok_or_else(|| {
        format!(
            "unknown color {raw:?}; a card takes red, orange, yellow, green, teal, blue, purple, or pink"
        )
    })
}

/// Checks the `??` cards among `blocks` as `parse_card` checks a card: a
/// `{{` in one must be a real cloze span. `Err` names the first bad card
/// by its place among the cards and its first words.
pub(super) fn check_markdown_cards(blocks: &[ParsedBlock]) -> Result<(), String> {
    let cards = blocks.iter().filter(|block| block.kind == BlockKind::Card);
    for (ix, card) in cards.enumerate() {
        if card.text.contains("{{") || card.text.contains("}}") {
            check_cloze(&card.text).map_err(|why| {
                let start: String = card.text.chars().take(30).collect();
                format!("card {} ({start:?}): {why}", ix + 1)
            })?;
        }
    }
    Ok(())
}

/// A warning for each `??` card among `blocks` with a question and no
/// answer, which shows nothing to turn over.
pub(super) fn cards_without_answers(blocks: &[ParsedBlock]) -> Vec<String> {
    blocks
        .iter()
        .filter(|block| block.kind == BlockKind::Card)
        .filter(|card| {
            !flumen_model::has_clozes(&card.text) && card.text.trim().lines().count() < 2
        })
        .map(|card| {
            let start: String = card.text.chars().take(40).collect();
            format!(
                "the card {start:?} has no answer; put it on the lines under the ?? line, or write a cloze"
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn cards_need_an_answer_or_a_real_cloze_span() {
        let err = |card: Value| parse_card(&card).unwrap_err();
        assert!(
            err(json!({ "question": "Q?", "answer": "  " })).starts_with("the answer is empty")
        );
        assert!(err(json!({ "question": "Q?" })).starts_with("the answer is empty"));
        assert!(
            err(json!({ "question": "Capital is {{c1::Paris}}", "answer": "x" }))
                .contains("send {\"cloze\"")
        );
        assert!(err(json!({ "cloze": "No span here" })).contains("has no {{c1::answer}} span"));
        assert_eq!(
            err(json!({ "cloze": "A {{c1:missing colon}} typo" })),
            "\"{{c1:missing colon}}\" has one colon after the number; write {{c1::answer}} with two"
        );
        assert!(parse_card(&json!({ "cloze": "Time is {{c1::12:30}} and {{c2::a:b}}" })).is_ok());
        assert!(parse_card(&json!({ "cloze": "Old style {{cloze: text}}" })).is_ok());
        assert!(err(json!({ "cloze": "Gas is {{c0::CO2}}" })).contains("start at 1"));
        assert!(err(json!({ "cloze": "{{c00::x}}" })).contains("start at 1"));
        assert!(parse_card(&json!({ "cloze": "{{c10::x}}" })).is_ok());
        for bare in ["Malformed {{c1}}", "Two {{c2 }} here", "{{C12}}"] {
            assert!(
                err(json!({ "cloze": bare })).contains("has no answer"),
                "{bare}"
            );
        }
        // A shorthand span whose answer merely starts with c is fine.
        assert!(parse_card(&json!({ "cloze": "The {{cat}} sat" })).is_ok());
        assert!(err(json!({ "cloze": "Empty {{c1::}} span" })).contains("has no"));
        let mixed = err(json!({ "cloze": "{{c1::Paris}} and {{c2::}}" }));
        assert!(
            mixed.starts_with("\"{{c2::}}\" isn't a cloze span"),
            "{mixed}"
        );
        let open = err(json!({ "cloze": "{{c1::Paris}} and {{c2::Lyon" }));
        assert!(
            open.starts_with("\"{{c2::Lyon\" has no closing }}"),
            "{open}"
        );
        // A lone span that never closes says so, not "no span".
        let lone = err(json!({ "cloze": "The capital is {{c1::Paris" }));
        assert!(
            lone.starts_with("\"{{c1::Paris\" has no closing }}"),
            "{lone}"
        );
        assert!(err(json!({ "cloze": "{{c1::a}}", "answer": "b" })).contains("not both"));
        assert!(err(json!({ "answer": "b" })).contains("needs its question"));

        let (text, _) =
            parse_card(&json!({ "cloze": "The **capital** is {{c1::Paris::city}}" })).unwrap();
        assert_eq!(text, "The capital is {{c1::Paris::city}}");
        assert!(flumen_model::has_clozes(&text));
        let (text, _) = parse_card(&json!({ "question": "Q?", "answer": "A\nmore" })).unwrap();
        assert_eq!(text, "Q?\nA\nmore");
        assert!(!flumen_model::has_clozes(&text));
    }

    #[test]
    fn markdown_cards_get_the_cloze_check_too() {
        let blocks = |md: &str| flumen_model::parse_markdown(md);
        assert_eq!(
            check_markdown_cards(&blocks(
                "?? Capital of France
Paris

?? Paris is in {{c1::France}}"
            )),
            Ok(())
        );
        let err = check_markdown_cards(&blocks(
            "?? Fine
Yes

?? Gas is {{c1:CO2}}",
        ))
        .unwrap_err();
        assert!(err.starts_with("card 2 (\"Gas is {{c1:CO2}}\")"), "{err}");
        assert!(err.contains("one colon"), "{err}");
        let err = check_markdown_cards(&blocks("?? The capital is {{c1::Paris")).unwrap_err();
        assert!(err.contains("has no closing }}"), "{err}");
        assert_eq!(
            cards_without_answers(&blocks(
                "?? Alone

?? Q
A

?? {{c1::x}} y"
            ))
            .len(),
            1
        );
        assert_eq!(card_color("Teal"), Ok(TagColor::Teal));
        assert!(
            card_color("mauve")
                .unwrap_err()
                .contains("a card takes red")
        );
    }
}
