use super::fixture::*;
use super::*;
use crate::connection::{BoxSide, Connection, ConnectionChange, End, Head, LineStyle, Tint};
use crate::export::json_canvas;
use crate::id::ConnectionId;
use crate::tag::TagColor;

const NOW: Timestamp = Timestamp::from_millis(9000);

fn connect(lib: &mut Lib, from: u8, to: u8) -> ConnectionId {
    let edit = Edit::AddConnection {
        from: (bx(from), BoxSide::Right),
        to: (bx(to), BoxSide::Left),
    };
    match lib.edit(space_id(), Selected::Nothing, edit, NOW) {
        Some(Selected::Connection(id)) => id,
        other => panic!("a new connection is picked, not {other:?}"),
    }
}

fn change(lib: &mut Lib, id: ConnectionId, change: ConnectionChange) {
    let edit = Edit::ChangeConnection { id, change };
    lib.edit(space_id(), Selected::Connection(id), edit, NOW)
        .expect("the change applies");
}

fn count(lib: &Lib) -> usize {
    doc(lib).connections().len()
}

fn two_boxes() -> Lib {
    canvas_with(&[&[(P, "one")], &[(P, "two")]])
}

#[test]
fn a_new_connection_has_one_arrowhead_at_its_end() {
    let mut lib = two_boxes();
    let id = connect(&mut lib, 1, 2);
    let made = doc(&lib).connection(id).unwrap();
    assert_eq!(
        (made.from().head, made.to().head),
        (Head::None, Head::Arrow)
    );
    assert_eq!((made.from().textbox, made.to().textbox), (bx(1), bx(2)));
    assert_eq!((made.tint(), made.label()), (Tint::Text, ""));
    assert_eq!(made.line(), LineStyle::Curve);
}

#[test]
fn a_box_cannot_connect_to_itself_or_to_a_box_that_is_gone() {
    let mut lib = two_boxes();
    let to_itself = Edit::AddConnection {
        from: (bx(1), BoxSide::Right),
        to: (bx(1), BoxSide::Left),
    };
    assert_eq!(
        lib.edit(space_id(), Selected::Nothing, to_itself, NOW),
        None
    );
    let to_nothing = Edit::AddConnection {
        from: (bx(1), BoxSide::Right),
        to: (bx(9), BoxSide::Left),
    };
    assert_eq!(
        lib.edit(space_id(), Selected::Nothing, to_nothing, NOW),
        None
    );
    assert_eq!(count(&lib), 0);
}

#[test]
fn several_connections_may_join_the_same_two_boxes() {
    let mut lib = two_boxes();
    let first = connect(&mut lib, 1, 2);
    let second = connect(&mut lib, 1, 2);
    assert_ne!(first, second);
    assert_eq!(count(&lib), 2);
}

#[test]
fn make_change_and_remove_each_undo_and_redo_as_one_step() {
    let mut lib = two_boxes();
    let id = connect(&mut lib, 1, 2);
    change(
        &mut lib,
        id,
        ConnectionChange::Tint(Tint::Tag(TagColor::Teal)),
    );
    change(
        &mut lib,
        id,
        ConnectionChange::Heads {
            from: Head::Arrow,
            to: Head::Arrow,
        },
    );
    change(
        &mut lib,
        id,
        ConnectionChange::Label(" due\nFriday ".into()),
    );
    let full = doc(&lib).connection(id).unwrap().clone();
    assert_eq!(full.label(), "due Friday", "a label is one clean line");

    lib.edit(
        space_id(),
        Selected::Connection(id),
        Edit::RemoveConnection { id },
        NOW,
    )
    .unwrap();
    assert_eq!(count(&lib), 0);

    assert_eq!(lib.undo(space_id(), NOW), Some(Selected::Connection(id)));
    assert_eq!(doc(&lib).connection(id), Some(&full), "the removal undoes");
    lib.undo(space_id(), NOW);
    assert_eq!(doc(&lib).connection(id).unwrap().label(), "");
    lib.undo(space_id(), NOW);
    assert_eq!(doc(&lib).connection(id).unwrap().to().head, Head::Arrow);
    assert_eq!(doc(&lib).connection(id).unwrap().from().head, Head::None);
    lib.undo(space_id(), NOW);
    assert_eq!(doc(&lib).connection(id).unwrap().tint(), Tint::Text);
    lib.undo(space_id(), NOW);
    assert_eq!(count(&lib), 0, "the make undoes");

    for _ in 0..4 {
        lib.redo(space_id(), NOW);
    }
    assert_eq!(doc(&lib).connection(id), Some(&full), "redo keeps the id");
    lib.redo(space_id(), NOW);
    assert_eq!(count(&lib), 0, "the removal redoes");
}

#[test]
fn deleting_a_box_deletes_its_connections_and_undo_brings_both_back_in_one_step() {
    let mut lib = canvas_with(&[&[(P, "one")], &[(P, "two")], &[(P, "three")]]);
    let gone = connect(&mut lib, 1, 2);
    let also_gone = connect(&mut lib, 3, 1);
    let kept = connect(&mut lib, 2, 3);
    let before = doc(&lib).clone();

    let edit = Edit::RemoveObjects {
        boxes: vec![bx(1)],
        strokes: vec![],
        kept: vec![],
    };
    lib.edit(space_id(), Selected::Nothing, edit, NOW).unwrap();
    assert!(doc(&lib).connection(gone).is_none());
    assert!(doc(&lib).connection(also_gone).is_none());
    assert!(doc(&lib).connection(kept).is_some(), "the other line stays");

    lib.undo(space_id(), NOW);
    assert!(
        doc(&lib).textbox(bx(1)).is_some(),
        "one undo brings the box"
    );
    assert_eq!(count(&lib), 3, "and every connection it had");
    assert_eq!(
        doc(&lib).connection(gone),
        before.connection(gone),
        "as it was"
    );

    lib.redo(space_id(), NOW);
    assert_eq!(count(&lib), 1, "redo takes them away again");
}

#[test]
fn removing_an_emptied_box_takes_its_connections_with_it() {
    let mut lib = canvas_with(&[&[(P, "")], &[(P, "two")]]);
    connect(&mut lib, 1, 2);
    let edit = Edit::RemoveEmptyBox {
        id: bx(1),
        kept: vec![],
    };
    lib.edit(space_id(), Selected::Nothing, edit, NOW).unwrap();
    assert_eq!(count(&lib), 0);
    lib.undo(space_id(), NOW);
    assert_eq!(count(&lib), 1);
}

#[test]
fn every_connection_change_reaches_the_store_in_its_batch() {
    let mut lib = two_boxes();
    let id = connect(&mut lib, 1, 2);
    let saved = |lib: &mut Lib| {
        recorded(lib)
            .into_iter()
            .flatten()
            .filter(|change| {
                matches!(
                    change,
                    Change::Connection(_) | Change::ConnectionRemoved { .. }
                )
            })
            .count()
    };
    assert_eq!(saved(&mut lib), 1, "the make is saved");
    change(&mut lib, id, ConnectionChange::Label("x".into()));
    assert_eq!(saved(&mut lib), 1, "the change is saved");
    let edit = Edit::RemoveObjects {
        boxes: vec![bx(2)],
        strokes: vec![],
        kept: vec![],
    };
    lib.edit(space_id(), Selected::Nothing, edit, NOW).unwrap();
    assert_eq!(saved(&mut lib), 1, "the box's removal saves the line's");
}

#[test]
fn a_border_is_set_undone_and_redone() {
    let mut lib = two_boxes();
    let teal = Some(Tint::Tag(TagColor::Teal));
    let edit = Edit::SetBorder {
        id: bx(1),
        border: teal,
    };
    lib.edit(space_id(), Selected::Nothing, edit, NOW).unwrap();
    assert_eq!(doc(&lib).textbox(bx(1)).unwrap().border(), teal);
    lib.undo(space_id(), NOW);
    assert_eq!(doc(&lib).textbox(bx(1)).unwrap().border(), None);
    lib.redo(space_id(), NOW);
    assert_eq!(doc(&lib).textbox(bx(1)).unwrap().border(), teal);
}

fn stored(id: u8, from: u8, to: u8) -> Connection {
    let end = |n| End {
        textbox: bx(n),
        side: BoxSide::Top,
        head: Head::None,
    };
    Connection::from_stored(
        ConnectionId::from_bytes(&[id; 16]).unwrap(),
        space_id(),
        end(from),
        end(to),
        Tint::Text,
        "",
        LineStyle::Curve,
        u64::from(id),
    )
    .unwrap()
}

#[test]
fn a_stored_connection_naming_a_missing_box_is_dropped_on_load() {
    let lib = two_boxes();
    let loaded =
        doc(&lib)
            .clone()
            .with_connections(vec![stored(1, 1, 2), stored(2, 1, 9), stored(3, 9, 2)]);
    let ids: Vec<ConnectionId> = loaded.connections().map(Connection::id).collect();
    assert_eq!(ids, vec![ConnectionId::from_bytes(&[1; 16]).unwrap()]);
}

#[test]
fn a_new_connection_paints_above_those_loaded_with_the_note() {
    let lib = two_boxes();
    let loaded = doc(&lib).clone().with_connections(vec![stored(7, 1, 2)]);
    let mut lib = Library::open(
        Snapshot {
            spaces: vec![canvas_at(0)],
            ui: UiState::new(Page::Spaces, Some(space_id())),
            open_document: Some(loaded),
            ..Snapshot::default()
        },
        vec![],
        Timestamp::from_millis(0),
    );
    let id = connect(&mut lib, 1, 2);
    assert_eq!(doc(&lib).connection(id).unwrap().seq(), 8);
}

fn canvas_json(lib: &Lib) -> String {
    json_canvas(doc(lib), "Board", |_| "png").0
}

#[test]
fn a_canvas_file_names_each_edges_nodes_sides_and_ends() {
    let mut lib = two_boxes();
    let id = connect(&mut lib, 1, 2);
    change(
        &mut lib,
        id,
        ConnectionChange::Tint(Tint::Tag(TagColor::Red)),
    );
    change(&mut lib, id, ConnectionChange::Label("say \"hi\"".into()));
    let json = canvas_json(&lib);

    let node = |n: u8| bx(n).to_string().replace('-', "");
    assert!(json.contains(&format!("\"id\":\"{}\",\"type\":\"text\"", node(1))));
    assert!(json.contains(&format!("\"id\":\"{}\",\"type\":\"text\"", node(2))));
    assert!(json.contains(&format!(
        "\"fromNode\":\"{}\",\"fromSide\":\"right\",\"fromEnd\":\"none\",\
         \"toNode\":\"{}\",\"toSide\":\"left\",\"toEnd\":\"arrow\"",
        node(1),
        node(2)
    )));
    assert!(json.contains("\"color\":\"1\""), "red is preset 1");
    assert!(
        json.contains(r#""label":"say \"hi\"""#),
        "the label is escaped"
    );
}

#[test]
fn a_canvas_file_writes_both_arrowheads_and_leaves_the_default_colour_out() {
    let mut lib = two_boxes();
    let id = connect(&mut lib, 2, 1);
    change(
        &mut lib,
        id,
        ConnectionChange::Heads {
            from: Head::Arrow,
            to: Head::None,
        },
    );
    let json = canvas_json(&lib);
    assert!(json.contains("\"fromEnd\":\"arrow\""));
    assert!(json.contains("\"toEnd\":\"none\""));
    assert!(
        !json.contains("\"color\""),
        "the text's colour has no value"
    );
    assert!(!json.contains("\"label\""), "no label, no key");
}

#[test]
fn an_empty_note_space_exports_as_an_empty_canvas() {
    let lib = canvas_with(&[]);
    assert_eq!(canvas_json(&lib), "{\n\t\"nodes\":[],\n\t\"edges\":[]\n}\n");
}
