//! **Open a folder...**: folders, tags, and links between the new notes.

use super::*;
use crate::{
    CanvasNodeSpec, CanvasShapeSpec, CanvasSpec, Look, ShapeKind, VaultBody, VaultFile, hash_tags,
    parse_markdown, vault_markdown,
};

fn now() -> Timestamp {
    Timestamp::from_millis(5000)
}

fn rough(_: &Document, _: crate::BoxId) -> [f32; 2] {
    [100., 22.]
}

fn page(path: &str, markdown: &str) -> VaultFile {
    let (body, front) = crate::read_front_matter(markdown);
    let mut tags = front.tags.clone();
    let blocks = parse_markdown(body);
    for tag in hash_tags(&blocks) {
        if !tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
            tags.push(tag);
        }
    }
    VaultFile {
        path: path.into(),
        tags,
        names: front.names_for(""),
        details: front.details,
        body: VaultBody::Page(blocks),
    }
}

fn title_of(lib: &Library<Vec<Vec<Change>>>, id: SpaceId) -> String {
    lib.space(id)
        .and_then(Space::title)
        .unwrap()
        .as_str()
        .to_owned()
}

fn links_in(lib: &Library<Vec<Vec<Change>>>, id: SpaceId) -> Vec<(String, SpaceId)> {
    lib.document(id)
        .unwrap()
        .iter()
        .flat_map(|(b, _)| {
            b.marks()
                .links()
                .iter()
                .filter_map(|l| {
                    Some((
                        b.text()[l.start as usize..l.end as usize].to_owned(),
                        l.target.note()?,
                    ))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn a_folder_comes_in_with_its_folders_tags_and_links() {
    let mut lib: Library<Vec<Vec<Change>>> =
        Library::open(Snapshot::default(), vec![], Timestamp::from_millis(1000));
    let files = vec![
        page(
            "Home.md",
            "---\ntags: [hub]\n---\n# Home\n\nSee [[Plan]], [[Work/Plan|the plan]], and [[Board]]. #start",
        ),
        page("Work/Plan.md", "Back to [[Home#Top]]. [[Nowhere]] stays."),
        page("Work/Deep/Plan.md", "A second plan, deeper."),
        VaultFile {
            path: "Board.canvas".into(),
            tags: vec![],
            names: vec![],
            details: vec![],
            body: VaultBody::Canvas {
                spec: CanvasSpec {
                    nodes: vec![CanvasNodeSpec {
                        height: None,
                        fill: None,
                        key: Some("n1".into()),
                        x: 0.,
                        y: 0.,
                        width: 200.,
                        border: None,
                        markdown: "[[Home]]".into(),
                        layer: None,
                        image: None,
                        alt: String::new(),
                        card: None,
                    }],
                    shapes: vec![CanvasShapeSpec {
                        title: String::new(),
                        key: Some("g1".into()),
                        kind: ShapeKind::Frame,
                        x: -20.,
                        y: -40.,
                        width: 400.,
                        height: 300.,
                        angle: 0.,
                        look: Look::default(),
                        layer: None,
                        label: None,
                    }],
                    edges: vec![],
                },
                frames: vec![("g1".into(), "Ideas".into())],
            },
        },
    ];
    let made = lib.import_vault("Vault", files, &rough, &[], now());
    assert_eq!(made.notes.len(), 4);
    assert!(made.emptied.is_empty());
    let [home, plan, deep, board] = made.notes[..] else {
        unreachable!()
    };
    let top = made.folder.unwrap();
    assert_eq!(lib.folder_path(top), "Vault");
    assert_eq!(lib.space_folder(home), Some(top));
    let work = lib.space_folder(plan).unwrap();
    assert_eq!(lib.folder_path(work), "Vault/Work");
    assert_eq!(
        lib.folder_path(lib.space_folder(deep).unwrap()),
        "Vault/Work/Deep"
    );
    assert_eq!(title_of(&lib, plan), "Plan");

    let tags: Vec<&str> = lib
        .space(home)
        .unwrap()
        .tags()
        .iter()
        .map(|t| lib.tag(*t).unwrap().name().as_str())
        .collect();
    assert_eq!(tags.len(), 2, "{tags:?}");
    assert!(tags.contains(&"hub") && tags.contains(&"start"));

    // `[[Plan]]` finds the shorter path of two, and a path finds its own.
    assert_eq!(
        links_in(&lib, home),
        vec![
            ("Plan".to_owned(), plan),
            ("the plan".to_owned(), plan),
            ("Board".to_owned(), board),
        ]
    );
    assert_eq!(links_in(&lib, plan), vec![("Home#Top".to_owned(), home)]);
    let doc = lib.document(plan).unwrap();
    assert!(doc.iter().any(|(b, _)| b.text().contains("[[Nowhere]]")));

    // The canvas's text links, and its group is a titled frame.
    assert_eq!(links_in(&lib, board), vec![("Home".to_owned(), home)]);
    let frame = lib.document(board).unwrap().shapes().next().unwrap();
    assert_eq!(frame.title(), "Ideas");

    // A second import of the same name gets a folder of its own.
    let again = lib.import_vault("Vault", vec![page("A.md", "a")], &rough, &[], now());
    assert_eq!(lib.folder_path(again.folder.unwrap()), "Vault 2");
}

#[test]
fn an_alias_goes_out_with_its_title_and_reads_back() {
    let mut lib: Library<Vec<Vec<Change>>> =
        Library::open(Snapshot::default(), vec![], Timestamp::from_millis(1000));
    let made = lib.import_vault(
        "V",
        vec![
            page("Home.md", "[[Plan|the plan]] and [[Plan]]"),
            page("Plan.md", "x"),
        ],
        &rough,
        &[],
        now(),
    );
    let titles = |id: SpaceId| {
        lib.space(id)
            .and_then(Space::title)
            .map(|t| t.as_str().to_owned())
    };
    let (md, _) = vault_markdown(
        lib.document(made.notes[0]).unwrap(),
        "files",
        &titles,
        |_| "png",
    );
    assert_eq!(md, "[[Plan|the plan]] and [[Plan]]\n");
}

#[test]
fn an_opened_page_takes_its_tags() {
    let mut lib: Library<Vec<Vec<Change>>> =
        Library::open(Snapshot::default(), vec![], Timestamp::from_millis(1000));
    let (id, left_off) = lib.import_page(
        Some("Plan"),
        parse_markdown("Hello"),
        &["work".into(), "Deep Work".into(), "".into()],
        &["ai"],
        now(),
    );
    assert_eq!(left_off, None);
    let mut names: Vec<&str> = lib
        .space(id)
        .unwrap()
        .tags()
        .iter()
        .map(|t| lib.tag(*t).unwrap().name().as_str())
        .collect();
    names.sort();
    assert_eq!(names, ["Deep Work", "work"]);
}

#[test]
fn undo_right_after_opening_a_file_keeps_its_text() {
    let mut lib: Library<Vec<Vec<Change>>> =
        Library::open(Snapshot::default(), vec![], Timestamp::from_millis(1000));
    let (id, _) = lib.import_page(Some("Plan"), parse_markdown("Hello"), &[], &[], now());
    assert_eq!(lib.undo(id, now()), None, "opening a file is no undo step");
    let text: Vec<&str> = lib
        .document(id)
        .unwrap()
        .iter()
        .map(|(block, _)| block.text())
        .collect();
    assert_eq!(text, ["Hello"]);
}

/// The tags of note `id`, by name, in order.
fn tag_names(lib: &Library<Vec<Vec<Change>>>, id: SpaceId) -> Vec<String> {
    let mut names: Vec<String> = lib
        .space(id)
        .unwrap()
        .tags()
        .iter()
        .map(|t| lib.tag(*t).unwrap().name().as_str().to_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn an_opened_file_never_takes_the_local_ai_tag() {
    let mut lib: Library<Vec<Vec<Change>>> =
        Library::open(Snapshot::default(), vec![], Timestamp::from_millis(1000));
    // Front matter and a `#tag` both name it, in any case, and so does the
    // tag the bridge is set to.
    let (id, left_off) = lib.import_page(
        Some("Plan"),
        parse_markdown("Hello"),
        &["AI".into(), "work".into(), "#llm-shared".into()],
        &["ai", "LLM-Shared"],
        now(),
    );
    assert_eq!(left_off.as_deref(), Some("AI"));
    assert_eq!(tag_names(&lib, id), ["work"]);
    assert_eq!(lib.ai_tag_id("ai"), None, "no ai tag was made");

    let made = lib.import_vault(
        "V",
        vec![
            page(
                "A.md",
                "---
tags: [ai, plan]
---
Text",
            ),
            page("B.md", "Shared #ai and #Ai/sub"),
        ],
        &rough,
        &["ai"],
        now(),
    );
    assert_eq!(made.left_off.as_deref(), Some("ai"));
    assert_eq!(tag_names(&lib, made.notes[0]), ["plan"]);
    assert_eq!(tag_names(&lib, made.notes[1]), ["Ai/sub"]);
    assert!(
        lib.ai_notes("ai").is_empty(),
        "no note is shared with AI apps"
    );
}

#[test]
fn a_folder_comes_in_a_few_notes_at_a_time() {
    let mut lib: Library<Vec<Vec<Change>>> =
        Library::open(Snapshot::default(), vec![], Timestamp::from_millis(1000));
    let files = (0..5)
        .map(|n| page(&format!("Sub/N{n}.md"), &format!("[[N{}]]", (n + 1) % 5)))
        .collect();
    let mut build = VaultBuild::new("V", files, lib.note_titles(), now());
    assert!(!lib.import_vault_step(&mut build, &rough, &[], now(), 2));
    assert_eq!((build.made().notes.len(), build.left()), (2, 3));
    // A link to a note still to come finds it once it is in.
    let first = build.made().notes[0];
    while !lib.import_vault_step(&mut build, &rough, &[], now(), 2) {}
    let made = build.into_made();
    assert_eq!(made.notes.len(), 5);
    assert_eq!(
        links_in(&lib, first),
        vec![("N1".to_owned(), made.notes[1])]
    );
    let sub = lib.space_folder(made.notes[0]).unwrap();
    assert!(
        made.notes
            .iter()
            .all(|id| lib.space_folder(*id) == Some(sub))
    );
}

#[test]
fn a_folder_deleted_while_it_comes_in_stops_the_rest() {
    let mut lib: Library<Vec<Vec<Change>>> =
        Library::open(Snapshot::default(), vec![], Timestamp::from_millis(1000));
    let files = (0..4).map(|n| page(&format!("N{n}.md"), "x")).collect();
    let mut build = VaultBuild::new("V", files, lib.note_titles(), now());
    assert!(!lib.import_vault_step(&mut build, &rough, &[], now(), 1));
    lib.delete_folder(build.made().folder.unwrap(), now())
        .unwrap();
    assert!(lib.import_vault_step(&mut build, &rough, &[], now(), 1));
    let made = build.into_made();
    assert_eq!((made.notes.len(), made.stopped), (1, 3));
}

#[test]
fn front_matter_gives_a_folder_note_its_other_names_and_details() {
    let mut lib: Library<Vec<Vec<Change>>> =
        Library::open(Snapshot::default(), vec![], Timestamp::from_millis(1000));
    let files = vec![
        page(
            "Trip.md",
            "---
title: Summer trip
aliases: [Holiday, trip]
status: draft
tags: [travel]
---
Body",
        ),
        page("Home.md", "See [[Holiday]] and [[Summer trip]]."),
    ];
    let made = lib.import_vault("Vault", files, &rough, &[], now());
    let (trip, home) = (made.notes[0], made.notes[1]);
    assert_eq!(
        title_of(&lib, trip),
        "Trip",
        "the file's name stays the title"
    );
    let space = lib.space(trip).unwrap();
    let names: Vec<&str> = space.names().iter().map(|n| n.as_str()).collect();
    assert_eq!(
        names,
        ["Summer trip", "Holiday"],
        "the title: first, and an alias that is the title left out"
    );
    let details: Vec<(&str, &str)> = space
        .details()
        .iter()
        .map(|d| (d.key(), d.value()))
        .collect();
    assert_eq!(details, [("status", "draft")]);
    assert_eq!(space.tags().len(), 1);
    assert_eq!(
        links_in(&lib, home),
        [
            ("Holiday".to_owned(), trip),
            ("Summer trip".to_owned(), trip)
        ],
        "a link by another name finds the note"
    );
}

#[test]
fn a_title_wins_over_another_name_in_a_folder_and_in_the_library() {
    let mut lib: Library<Vec<Vec<Change>>> =
        Library::open(Snapshot::default(), vec![], Timestamp::from_millis(1000));
    let held = lib.create_space(Layout::Pages, Timestamp::from_millis(1000));
    lib.rename_space(held, "Plan", Timestamp::from_millis(1001));
    let files = vec![
        page("Other.md", "---\naliases: [Plan, Roadmap]\n---\nBody"),
        page("Home.md", "See [[Plan]] and [[Roadmap]]."),
    ];
    let made = lib.import_vault("Vault", files, &rough, &[], now());
    let (other, home) = (made.notes[0], made.notes[1]);
    assert_eq!(
        links_in(&lib, home),
        [("Plan".to_owned(), held), ("Roadmap".to_owned(), other)],
        "the held note's title beats the new file's other name"
    );
}
