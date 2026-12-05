//! Links between notes: Linked from, link text that follows a title, the
//! Trash, and `[[Title]]` in Markdown.

use std::collections::BTreeSet;

use super::fixture::*;
use super::*;
use crate::{Fragment, LinkSpan, LinkTarget, OrderKey, link_note_titles, markdown, parse_markdown};

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

/// Links `note` at block `n`'s `offset`, as `[[` and a pick do.
fn link_to(lib: &mut Lib, n: u8, offset: u32, note: SpaceId, text: &str) {
    let edit = Edit::InsertLink {
        range: range(lib, at(n, offset), at(n, offset)),
        text: text.into(),
        link: LinkTarget::Note(note),
    };
    apply_at(lib, caret(at(n, offset)), edit).unwrap();
}

/// Each note link in `space` as its text and its note.
fn note_links_in(lib: &Lib, space: SpaceId) -> Vec<(String, SpaceId)> {
    lib.document(space)
        .unwrap()
        .iter()
        .flat_map(|(b, _)| {
            b.marks()
                .links()
                .iter()
                .filter_map(|l| {
                    let text = b.text()[l.start as usize..l.end as usize].to_owned();
                    Some((text, l.target.note()?))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn texts(lib: &Lib, space: SpaceId) -> Vec<String> {
    lib.document(space)
        .unwrap()
        .iter()
        .map(|(b, _)| b.text().to_owned())
        .collect()
}

/// A note page `title`, made in memory, with one empty line.
fn page(lib: &mut Lib, title: &str) -> SpaceId {
    lib.create_named_page(title, NOW).unwrap()
}

/// Links `note` at the start of `space`'s first line.
fn link_at_start(lib: &mut Lib, space: SpaceId, note: SpaceId, text: &str) {
    let start = lib.document(space).unwrap().start().unwrap();
    let range = lib.document(space).unwrap().range(start, start).unwrap();
    lib.edit(
        space,
        Selected::Text(Selection::caret(start)),
        Edit::InsertLink {
            range,
            text: text.into(),
            link: LinkTarget::Note(note),
        },
        NOW,
    )
    .unwrap();
}

#[test]
fn renaming_a_note_retitles_each_link_to_it_but_not_an_alias() {
    let mut lib = lib_with(&[(P, "see "), (P, "and ")]);
    let plan = page(&mut lib, "Plan");
    link_to(&mut lib, 1, 4, plan, "Plan");
    link_to(&mut lib, 2, 4, plan, "the plan");
    recorded(&mut lib);

    lib.rename_space(plan, "Q3 plan", t(2000));
    assert_eq!(texts(&lib, space_id()), vec!["see Q3 plan", "and the plan"]);
    assert_eq!(
        note_links_in(&lib, space_id()),
        vec![("Q3 plan".into(), plan), ("the plan".into(), plan)],
        "the link keeps its note, and the alias its text"
    );
    let batches = recorded(&mut lib);
    assert_eq!(batches.len(), 2, "the rename, then the links in one batch");
    assert!(
        batches[1]
            .iter()
            .any(|c| matches!(c, Change::Block(b) if b.text() == "see Q3 plan"))
    );

    lib.undo(space_id(), t(3000));
    assert_eq!(
        texts(&lib, space_id()),
        vec!["see Plan", "and the plan"],
        "a relabel is one undo step in the note that links"
    );
}

#[test]
fn a_typed_title_change_reaches_the_links_and_marks_on_the_link_stay() {
    let mut lib = lib_with(&[(P, "see ")]);
    let plan = page(&mut lib, "Plan");
    link_to(&mut lib, 1, 4, plan, "Plan");
    lib.rename_space(plan, "Plan B", t(2000));
    lib.rename_space(plan, "Plan C", t(3000));
    assert_eq!(texts(&lib, space_id()), vec!["see Plan C"]);
    assert_eq!(
        note_links_in(&lib, space_id()),
        vec![("Plan C".into(), plan)]
    );

    lib.undo(space_id(), t(4000));
    assert_eq!(
        texts(&lib, space_id()),
        vec!["see Plan"],
        "relabels a moment apart are one undo step"
    );
    lib.redo(space_id(), t(5000));
    lib.rename_space(plan, "Plan D", t(60_000));
    lib.undo(space_id(), t(61_000));
    assert_eq!(
        texts(&lib, space_id()),
        vec!["see Plan C"],
        "a relabel long after is a step of its own"
    );
}

#[test]
fn linked_from_lists_each_note_once_without_the_trash_or_itself() {
    let mut lib = lib_with(&[(P, "see "), (P, "again ")]);
    let plan = page(&mut lib, "Plan");
    let other = page(&mut lib, "Other");
    link_to(&mut lib, 1, 4, plan, "Plan");
    link_to(&mut lib, 2, 6, plan, "Plan");
    link_at_start(&mut lib, other, plan, "Plan");
    link_at_start(&mut lib, plan, plan, "Plan");

    let from = |lib: &Lib| -> Vec<(SpaceId, String)> {
        lib.linked_from(plan)
            .into_iter()
            .map(|f| (f.space, f.line))
            .collect()
    };
    assert_eq!(
        from(&lib),
        vec![(other, "Plan".into()), (space_id(), "see Plan".into())],
        "by name, Untitled after Other, each with its first linking line"
    );
    lib.trash_space(other, t(2000));
    assert_eq!(from(&lib), vec![(space_id(), "see Plan".into())]);
    lib.restore_space(other, t(3000));
    assert_eq!(from(&lib).len(), 2);
}

#[test]
fn a_link_shows_a_note_in_the_trash_and_one_deleted_for_good() {
    let mut lib = lib_with(&[(P, "see ")]);
    let plan = page(&mut lib, "Plan");
    link_to(&mut lib, 1, 4, plan, "Plan");
    assert_eq!(lib.note_link_state(plan), NoteLinkState::Live);
    lib.trash_space(plan, t(2000));
    assert_eq!(lib.note_link_state(plan), NoteLinkState::Trashed);
    lib.empty_trash(t(3000));
    assert_eq!(lib.note_link_state(plan), NoteLinkState::Gone);
    assert_eq!(
        texts(&lib, space_id()),
        vec!["see Plan"],
        "the link keeps its last title"
    );
}

#[test]
fn a_note_not_read_yet_counts_and_takes_a_new_title_when_it_loads() {
    let source = SpaceId::from_bytes(&[0x0b; 16]).unwrap();
    let plan = SpaceId::from_bytes(&[0x0c; 16]).unwrap();
    let note = |id: SpaceId, title: &str| {
        Space::from_stored(
            id,
            Layout::Pages,
            Title::parse(title),
            Lifecycle::Active,
            t(0),
            t(0),
            None,
            false,
            BTreeSet::new(),
        )
        .unwrap()
    };
    let block_id = id(7);
    let mut lib: Lib = Library::open(
        Snapshot {
            spaces: vec![note(source, "Reading"), note(plan, "Plan")],
            ui: UiState::new(Page::Spaces, None),
            note_links: vec![StoredNoteLink {
                target: plan,
                space: source,
                block: block_id,
                line: "see Plan".into(),
            }],
            ..Snapshot::default()
        },
        vec![],
        t(0),
    );
    assert_eq!(
        lib.linked_from(plan),
        vec![LinkedFrom {
            space: source,
            block: block_id,
            line: "see Plan".into(),
        }]
    );
    lib.rename_space(plan, "Q3 plan", t(1000));
    assert_eq!(lib.notes_to_relabel(), vec![source]);

    let text = "see Plan";
    let marks = Marks::plain(text.len() as u32)
        .with_links(
            text,
            vec![LinkSpan {
                start: 4,
                end: 8,
                target: LinkTarget::Note(plan),
            }],
        )
        .unwrap();
    let block = Block::from_stored(
        block_id,
        source,
        None,
        OrderKey::from_bytes(vec![0x10]).unwrap(),
        P,
        text.into(),
        marks,
        None,
    )
    .unwrap();
    lib.attach_document(
        Document::pages(source, vec![block], vec![]).unwrap(),
        t(2000),
    );
    assert_eq!(texts(&lib, source), vec!["see Q3 plan"]);
    assert!(lib.notes_to_relabel().is_empty());
    assert_eq!(lib.linked_from(plan)[0].line, "see Q3 plan");
}

#[test]
fn a_copy_inside_flumen_keeps_a_note_link() {
    let mut lib = lib_with(&[(P, "see "), (P, "")]);
    let plan = page(&mut lib, "Plan");
    link_to(&mut lib, 1, 4, plan, "Plan");
    let copied = Fragment::of(doc(&lib), range(&lib, at(1, 0), at(1, 8))).unwrap();
    assert!(copied.is_rich());
    let edit = Edit::PasteFragment {
        range: range(&lib, at(2, 0), at(2, 0)),
        fragment: copied,
    };
    apply_at(&mut lib, caret(at(2, 0)), edit).unwrap();
    assert_eq!(
        note_links_in(&lib, space_id()),
        vec![("Plan".into(), plan), ("Plan".into(), plan)]
    );
}

#[test]
fn markdown_writes_a_note_link_as_its_title_in_double_brackets_and_reads_it_back() {
    let mut lib = lib_with(&[(P, "see "), (P, "plain [[not a link]]")]);
    let plan = page(&mut lib, "Plan");
    link_to(&mut lib, 1, 4, plan, "Plan");
    let (md, _) = markdown(doc(&lib), "Note", vec![], |_| None::<&str>);
    assert_eq!(md, "see [[Plan]]\n\nplain \\[\\[not a link\\]\\]\n");

    let mut blocks = parse_markdown(&md);
    link_note_titles(&mut blocks, &|title| (title == "Plan").then_some(plan));
    assert_eq!(blocks[0].text, "see Plan");
    assert_eq!(blocks[0].marks.links()[0].target, LinkTarget::Note(plan));
    assert_eq!(
        blocks[1].text, "plain [[not a link]]",
        "escaped brackets stay text"
    );
    assert!(blocks[1].marks.links().is_empty());

    // A `(` just after a link would make `[[Plan]](x)` read as a web link.
    let mut lib = lib_with(&[(P, "see (draft)")]);
    let plan = page(&mut lib, "Plan");
    link_to(&mut lib, 1, 4, plan, "Plan");
    let (md, _) = markdown(doc(&lib), "Note", vec![], |_| None::<&str>);
    let mut blocks = parse_markdown(&md);
    link_note_titles(&mut blocks, &|title| (title == "Plan").then_some(plan));
    assert_eq!(blocks[0].text, "see Plan(draft)", "{md}");
    assert_eq!(blocks[0].marks.links()[0].target, LinkTarget::Note(plan));
    assert_eq!(blocks[0].marks.links()[0].range(), 4..8);

    let mut blocks = parse_markdown("**see [[Nowhere]] and [[Plan|the plan]]**");
    link_note_titles(&mut blocks, &|title| (title == "Plan").then_some(plan));
    assert_eq!(blocks[0].text, "see [[Nowhere]] and the plan");
    let link = &blocks[0].marks.links()[0];
    assert_eq!((link.start, link.end), (20, 28));
    assert!(
        blocks[0].marks.covers(20..28, crate::Mark::Bold),
        "the link keeps the marks around it"
    );
}

#[test]
fn import_links_a_title_exactly_first_then_ignoring_case_and_the_older_of_two() {
    let mut lib = lib_with(&[(P, "")]);
    let older = lib.create_named_page("reading", t(10)).unwrap();
    let _newer = lib.create_named_page("Reading", t(20)).unwrap();
    let exact = lib.create_named_page("Plan", t(30)).unwrap();
    let shout = lib.create_named_page("PLAN", t(5)).unwrap();
    let names = note_links::NoteNames::of(lib.spaces.values());
    assert_eq!(names.find("Plan"), Some(exact), "the exact title wins");
    assert_eq!(
        names.find("READING"),
        Some(older),
        "of two by case, the older"
    );
    assert_eq!(names.find("Missing"), None);

    let (id, _) = lib.import_page(
        Some("Imported"),
        parse_markdown("See [[plan]] and [[Missing]]"),
        &[],
        &[],
        t(40),
    );
    let text = &texts(&lib, id)[0];
    assert_eq!(text, "See plan and [[Missing]]");
    assert_eq!(
        note_links_in(&lib, id),
        vec![("plan".into(), shout)],
        "no title is exactly plan, so the older of Plan and PLAN"
    );
}

#[test]
fn the_ai_bridge_links_only_notes_it_may_see_and_keeps_links_a_note_holds() {
    let mut lib = lib_with(&[(P, "")]);
    let private = lib.create_named_page("Private", NOW).unwrap();
    let (shared, _) = lib
        .create_ai_page(Some("Shared"), parse_markdown("open"), "ai", &[], NOW)
        .unwrap();
    let (made, _) = lib
        .create_ai_page(
            Some("Made"),
            parse_markdown("[[Private]] and [[Shared]]"),
            "ai",
            &[],
            NOW,
        )
        .unwrap();
    assert_eq!(texts(&lib, made), vec!["[[Private]] and Shared"]);
    assert_eq!(note_links_in(&lib, made), vec![("Shared".into(), shared)]);

    // A link someone made by hand to a note the bridge can't see survives
    // the bridge writing the block back: a change that would touch it is
    // refused, and one beside it leaves it where it is.
    let (hand, _) = lib
        .create_ai_page(Some("Hand"), parse_markdown(" and more"), "ai", &[], NOW)
        .unwrap();
    link_at_start(&mut lib, hand, private, "Private");
    let first = lib.document(hand).unwrap().iter().next().unwrap().0.id();
    let change = |markdown: &str| PageOp::UpdateBlock {
        block_id: first,
        kind: None,
        markdown: Some(markdown.into()),
        done: None,
        lang: None,
    };
    let kept = vec![("Private".into(), private)];
    let refused = lib.apply_ai_page_ops(hand, "ai", None, vec![change("[[Private]] now")], NOW);
    assert!(refused.is_err());
    assert_eq!(note_links_in(&lib, hand), kept);
    // Words after it, written against the bridge's copy, go in, and the
    // link stays.
    let hidden = |id: SpaceId| (id == private).then(|| "Private".to_owned());
    let (shown, _) = lib.document(hand).unwrap().masked_block(0, &hidden);
    assert_eq!(shown, format!("{}and more", crate::export::PRIVATE_LINK));
    lib.apply_ai_page_ops(hand, "ai", None, vec![change(&format!("{shown} now"))], NOW)
        .unwrap();
    assert_eq!(texts(&lib, hand), vec!["Privateand more now"]);
    assert_eq!(note_links_in(&lib, hand), kept);
}

#[test]
fn a_link_to_a_note_the_caller_cant_see_shows_neither_the_link_nor_its_title() {
    let mut lib = lib_with(&[(P, "see ")]);
    let secret = page(&mut lib, "Secret merger");
    let seen = page(&mut lib, "Plan");
    let host = space_id();
    link_to(&mut lib, 1, 4, secret, "Secret merger");
    link_to(&mut lib, 1, 0, seen, "Plan ");
    link_to(&mut lib, 1, 0, secret, "my alias ");
    let paths = |id: SpaceId| -> Option<(String, String)> {
        if id == secret {
            Some(("Secret merger".into(), String::new()))
        } else if id == seen {
            Some(("Plan".into(), "Projects/Plan".into()))
        } else {
            None
        }
    };
    let (md, _) = crate::ai_markdown(lib.document(host).unwrap(), "note", &paths, |_| "png");
    assert!(!md.contains("Secret"), "{md}");
    assert!(md.contains(crate::export::PRIVATE_LINK), "{md}");
    assert!(
        md.contains("my alias") && !md.contains("[[my alias"),
        "{md}"
    );
    assert!(md.contains("[[Plan]]"), "a visible note still links: {md}");
}

#[test]
fn a_copy_for_a_reader_names_no_note_it_cant_see() {
    let mut lib = lib_with(&[(P, "see ")]);
    let secret = page(&mut lib, "Secret merger");
    let seen = page(&mut lib, "Plan");
    let host = space_id();
    link_to(&mut lib, 1, 4, secret, "Secret merger");
    link_to(&mut lib, 1, 0, seen, "Plan ");
    link_to(&mut lib, 1, 0, secret, "my alias ");
    let hidden = |id: SpaceId| (id == secret).then(|| "Secret merger".to_owned());
    let doc = lib.document(host).unwrap();
    let shown = doc.hiding_links(&hidden).unwrap();
    let text: Vec<String> = shown.iter().map(|(b, _)| b.text().to_owned()).collect();
    let text = text.join("\n");
    assert!(!text.contains("Secret"), "{text}");
    assert!(text.contains(crate::export::PRIVATE_LINK), "{text}");
    assert!(text.contains("my alias") && text.contains("Plan"), "{text}");
    // Only the link to the note it sees is a link still.
    let linked: Vec<SpaceId> = shown
        .iter()
        .flat_map(|(b, _)| {
            b.marks()
                .links()
                .iter()
                .filter_map(|l| l.target.note())
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(linked, vec![seen]);
    assert!(doc.hiding_links(&|_| None).is_none(), "nothing to hide");
    // Its Linked from line, and plain text, hide it the same way.
    let from = lib.linked_from(seen);
    let line = lib.linked_line(&from[0], &hidden);
    assert!(
        !line.contains("Secret") && line.contains(crate::export::PRIVATE_LINK),
        "{line}"
    );
    let block = doc.iter().next().unwrap().0;
    let plain = crate::export::hide_links(block.text(), block.marks(), &hidden);
    assert!(!plain.contains("Secret"), "{plain}");
}
