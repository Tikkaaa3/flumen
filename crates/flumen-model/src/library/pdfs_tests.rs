use super::*;
use crate::pdf::{Located, PdfSeen};
use crate::{ImageHash, Layout, Lifecycle, Page, UiState};

type Lib = Library<Vec<Vec<Change>>>;

const DAY: i64 = 24 * 60 * 60 * 1000;

fn t(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn empty() -> Lib {
    Library::open(
        Snapshot {
            ui: UiState::new(Page::Spaces, None),
            ..Snapshot::default()
        },
        vec![],
        t(0),
    )
}

fn seen(path: &str, byte: u8) -> PdfSeen {
    PdfSeen {
        path: path.into(),
        hash: ImageHash::from_bytes([byte; 32]),
        size: 1000 + u64::from(byte),
        modified: Some(i64::from(byte)),
        pages: 3,
    }
}

fn changes(lib: &mut Lib) -> Vec<Change> {
    std::mem::take(&mut *lib.sink)
        .into_iter()
        .flatten()
        .collect()
}

#[test]
fn a_linked_pdf_is_a_named_note_with_its_file_record_saved_with_it() {
    let mut lib = empty();
    let added = lib.add_pdf(seen(r"C:\Docs\Report.PDF", 1), false, t(10));
    let Added::New(id) = added else {
        panic!("a new note: {added:?}")
    };
    let space = lib.space(id).unwrap();
    assert_eq!(space.layout(), Layout::Pdf);
    assert_eq!(space.title().map(|t| t.as_str()), Some("Report"));
    assert!(!space.auto_title(), "a PDF's name is its file's");
    assert_eq!(lib.ui().open_space(), Some(id), "it opens in the tabs");
    let pdf = lib.pdf(id).unwrap();
    assert_eq!(pdf.path(), r"C:\Docs\Report.PDF");
    assert!(!pdf.is_kept(), "linked by default");
    assert!(
        !lib.needs_document(id),
        "a new PDF note's document of marks is in memory already"
    );
    let batches = std::mem::take(&mut *lib.sink);
    assert!(
        batches[0]
            .iter()
            .any(|c| matches!(c, Change::Space(s) if s.id() == id))
            && batches[0]
                .iter()
                .any(|c| matches!(c, Change::Pdf(p) if p.space() == id)),
        "the note and its file record commit together: {:?}",
        batches[0]
    );
}

#[test]
fn opening_the_same_file_again_opens_its_note_and_notes_a_change() {
    let mut lib = empty();
    let id = lib.add_pdf(seen(r"C:\Docs\a.pdf", 1), false, t(10)).id();
    lib.close_space();
    assert_eq!(
        lib.add_pdf(seen("c:/docs/A.pdf", 1), false, t(20)),
        Added::Existing { id, changed: false }
    );
    assert_eq!(lib.ui().open_space(), Some(id));
    assert_eq!(
        lib.add_pdf(seen(r"C:\Docs\a.pdf", 2), false, t(30)),
        Added::Existing { id, changed: true },
        "another app saved the file"
    );
    assert_eq!(lib.pdf(id).unwrap().hash(), ImageHash::from_bytes([2; 32]));
    lib.trash_space(id, t(40));
    assert_eq!(
        lib.add_pdf(seen(r"C:\Docs\a.pdf", 2), false, t(50)).id(),
        id,
        "a PDF in the Trash comes back rather than twice"
    );
    assert!(lib.space(id).unwrap().is_active());
}

#[test]
fn locate_takes_the_same_bytes_at_once_and_a_changed_file_only_when_confirmed() {
    let mut lib = empty();
    let id = lib.add_pdf(seen(r"C:\Docs\a.pdf", 1), false, t(10)).id();
    let task = lib.add_task("Read it", None, t(11)).unwrap();
    lib.link_task(task, id);
    lib.tag_space(id, &crate::TagName::parse("work").unwrap(), t(12))
        .unwrap();
    changes(&mut lib);

    assert_eq!(
        lib.locate_pdf(id, seen(r"D:\Moved\a.pdf", 1), false),
        Ok(Located::Taken)
    );
    assert_eq!(lib.pdf(id).unwrap().path(), r"D:\Moved\a.pdf");
    assert!(
        matches!(changes(&mut lib).as_slice(), [Change::Pdf(p)] if p.path() == r"D:\Moved\a.pdf"),
        "only the file record changes"
    );

    assert_eq!(
        lib.locate_pdf(id, seen(r"E:\b.pdf", 9), false),
        Ok(Located::Changed),
        "other bytes ask first"
    );
    assert_eq!(
        lib.pdf(id).unwrap().path(),
        r"D:\Moved\a.pdf",
        "nothing changed"
    );
    assert!(changes(&mut lib).is_empty());

    assert_eq!(
        lib.locate_pdf(id, seen(r"E:\b.pdf", 9), true),
        Ok(Located::Taken)
    );
    assert_eq!(lib.pdf(id).unwrap().hash(), ImageHash::from_bytes([9; 32]));
    assert_eq!(lib.task_spaces(task), vec![id], "its links stay");
    assert_eq!(lib.space(id).unwrap().tags().len(), 1, "its tags stay");
    assert!(
        lib.locate_pdf(SpaceId::INBOX, seen("x.pdf", 1), true)
            .is_err()
    );
}

#[test]
fn a_kept_copy_is_one_per_hash_and_counted_with_every_note_that_keeps_it() {
    let mut lib = empty();
    let a = lib.add_pdf(seen(r"C:\a.pdf", 5), true, t(10)).id();
    let b = lib.add_pdf(seen(r"C:\copy of a.pdf", 5), true, t(20)).id();
    let c = lib.add_pdf(seen(r"C:\c.pdf", 6), false, t(30)).id();
    assert!(lib.pdf(a).unwrap().is_kept() && !lib.pdf(c).unwrap().is_kept());
    let copies = lib.kept_copies();
    assert_eq!(copies.len(), 1, "two notes keep one copy: {copies:?}");
    assert_eq!(
        copies[0].notes,
        vec![a, b].into_iter().collect::<Vec<_>>().tap_sort()
    );
    assert_eq!(copies[0].size, 1005);
    assert!(copies[0].used);
    assert_eq!(
        lib.kept_hashes().into_iter().collect::<Vec<_>>(),
        vec![ImageHash::from_bytes([5; 32])]
    );

    assert_eq!(lib.remove_pdf_copy(a), Ok(None), "b still keeps it");
    assert!(!lib.pdf(a).unwrap().is_kept(), "a links to its file again");
    assert_eq!(
        lib.remove_pdf_copy(b),
        Ok(Some(ImageHash::from_bytes([5; 32]))),
        "no note keeps it now, so its file can go"
    );
    assert!(lib.kept_copies().is_empty());

    lib.keep_pdf_copy(c, seen(r"C:\c.pdf", 6)).unwrap();
    assert!(lib.pdf(c).unwrap().is_kept(), "Keep a copy in Flumen");
}

trait TapSort {
    fn tap_sort(self) -> Self;
}

impl TapSort for Vec<SpaceId> {
    fn tap_sort(mut self) -> Self {
        self.sort();
        self
    }
}

#[test]
fn deleting_a_trashed_pdf_for_good_removes_its_rows_and_frees_its_copy() {
    let mut lib = empty();
    let id = lib.add_pdf(seen(r"C:\a.pdf", 7), true, t(10)).id();
    let task = lib.add_task("Read it", None, t(11)).unwrap();
    lib.link_task(task, id);
    lib.tag_space(id, &crate::TagName::parse("papers").unwrap(), t(12))
        .unwrap();
    assert!(
        lib.delete_pdf_for_good(id).is_err(),
        "only a PDF in the Trash"
    );
    lib.trash_space(id, t(20));
    changes(&mut lib);

    assert_eq!(
        lib.delete_pdf_for_good(id),
        Ok(Some(ImageHash::from_bytes([7; 32])))
    );
    assert!(lib.space(id).is_none() && lib.pdf(id).is_none());
    assert!(lib.task_spaces(task).is_empty(), "its link goes");
    let batch = changes(&mut lib);
    assert!(
        batch
            .iter()
            .any(|c| matches!(c, Change::SpaceRemoved { id: gone } if *gone == id))
    );
    assert!(
        batch
            .iter()
            .any(|c| matches!(c, Change::LinkRemoved { .. }))
    );
    assert!(
        batch.iter().any(|c| matches!(c, Change::TagRemoved { .. })),
        "a tag no note carries goes too: {batch:?}"
    );
    assert!(lib.kept_copies().is_empty());
    assert!(lib.delete_pdf_for_good(id).is_err(), "already gone");
}

#[test]
fn a_damaged_kept_copy_keeps_its_hash_and_takes_only_the_page_count() {
    let mut lib = empty();
    let id = lib.add_pdf(seen(r"C:\a.pdf", 9), true, t(10)).id();
    changes(&mut lib);
    let kept = ImageHash::from_bytes([9; 32]);

    // The copy under `kept` now holds other bytes, with another page count.
    let mut read = seen(r"C:\a.pdf", 10);
    read.pages = 2;
    assert!(lib.pdf_seen(id, read.clone()), "the page count changed");
    let pdf = lib.pdf(id).unwrap();
    assert_eq!(pdf.hash(), kept, "the note still names the copy it kept");
    assert!(pdf.is_kept());
    assert_eq!(pdf.pages(), 2);
    assert_eq!(pdf.size(), 1009, "the size is the kept one's");
    assert_eq!(
        lib.kept_hashes().into_iter().collect::<Vec<_>>(),
        vec![kept]
    );
    let batch = changes(&mut lib);
    assert!(
        batch
            .iter()
            .all(|c| !matches!(c, Change::Pdf(p) if p.hash() != kept)),
        "no row names the damaged bytes: {batch:?}"
    );

    assert!(!lib.pdf_seen(id, read), "nothing more to take");

    // A linked note still takes the bytes it reads, as another app's save.
    let linked = lib.add_pdf(seen(r"C:\b.pdf", 11), false, t(20)).id();
    assert!(lib.pdf_seen(linked, seen(r"C:\b.pdf", 12)));
    assert_eq!(
        lib.pdf(linked).unwrap().hash(),
        ImageHash::from_bytes([12; 32])
    );
}

#[test]
fn a_shared_copy_stays_while_another_note_keeps_it() {
    let mut lib = empty();
    let a = lib.add_pdf(seen(r"C:\a.pdf", 8), true, t(10)).id();
    let _b = lib.add_pdf(seen(r"C:\b.pdf", 8), true, t(10)).id();
    lib.trash_space(a, t(20));
    assert_eq!(lib.delete_pdf_for_good(a), Ok(None));
    assert_eq!(lib.kept_copies().len(), 1);
}

#[test]
fn a_copy_only_trashed_notes_keep_is_offered_after_ninety_days_unopened() {
    let mut lib = empty();
    let id = lib.add_pdf(seen(r"C:\a.pdf", 4), true, t(DAY)).id();
    let other = lib.add_pdf(seen(r"C:\b.pdf", 3), true, t(DAY)).id();
    lib.open_space(id, t(2 * DAY));
    lib.trash_space(id, t(3 * DAY));
    assert!(
        lib.copies_to_offer(t(91 * DAY)).is_empty(),
        "opened 89 days ago"
    );
    let offered = lib.copies_to_offer(t(92 * DAY));
    assert_eq!(offered.len(), 1, "{offered:?}");
    assert_eq!(offered[0].hash, ImageHash::from_bytes([4; 32]));
    changes(&mut lib);
    assert_eq!(
        lib.remove_pdf_copy(id),
        Ok(Some(ImageHash::from_bytes([4; 32])))
    );
    assert!(
        !lib.pdf(id).unwrap().is_kept(),
        "the note links to its file again"
    );
    assert!(matches!(
        lib.space(id).unwrap().lifecycle(),
        Lifecycle::Trashed { .. }
    ));
    assert!(lib.pdf(other).unwrap().is_kept());
    assert!(
        changes(&mut lib)
            .iter()
            .all(|c| matches!(c, Change::Pdf(_))),
        "nothing else goes"
    );
}

#[test]
fn a_pdfs_text_is_stored_for_search_and_only_for_a_pdf() {
    let mut lib = empty();
    let id = lib.add_pdf(seen(r"C:\a.pdf", 1), false, t(10)).id();
    changes(&mut lib);
    lib.index_pdf_text(id, vec!["one".into(), "two".into()]);
    lib.index_pdf_text(SpaceId::INBOX, vec!["no".into()]);
    assert_eq!(
        changes(&mut lib),
        vec![Change::PdfText {
            space: id,
            pages: vec!["one".into(), "two".into()]
        }]
    );
}

#[test]
fn a_file_name_loses_its_folder_and_its_pdf() {
    assert_eq!(file_title(r"C:\a\Big Report.pdf"), "Big Report");
    assert_eq!(file_title("d/e.PDF"), "e");
    assert_eq!(file_title("notes.txt"), "notes.txt");
    assert_eq!(file_title(".pdf"), "");
}

// ---- Marks ---------------------------------------------------------------

fn stroke_at(x: f32) -> crate::Edit {
    crate::Edit::AddStroke {
        anchor: crate::InkAnchor::Canvas { origin: [x, 40.] },
        width: crate::InkWidth::Medium,
        color: crate::InkColor::Red,
        points: vec![[0., 0.], [20., 5.]],
    }
}

fn marks_changes(batch: &[Change]) -> Vec<crate::PdfMarks> {
    batch
        .iter()
        .filter_map(|c| match c {
            Change::PdfMarks(m) => Some(m.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn drawing_on_a_pdf_puts_its_file_behind_in_the_same_batch_and_undo_keeps_it_behind() {
    let mut lib = empty();
    let Added::New(id) = lib.add_pdf(seen(r"C:\Docs.pdf", 1), false, t(10)) else {
        panic!()
    };
    assert!(!lib.pdf_behind(id), "a new PDF is not behind");
    std::mem::take(&mut *lib.sink);
    lib.edit(id, crate::Selected::Nothing, stroke_at(10.), t(20))
        .expect("a stroke draws on a PDF note's page");
    assert!(lib.pdf_behind(id));
    let batches = std::mem::take(&mut *lib.sink);
    assert_eq!(batches.len(), 1, "one batch: {batches:?}");
    assert!(batches[0].iter().any(|c| matches!(c, Change::Stroke(_))));
    assert_eq!(
        marks_changes(&batches[0])
            .iter()
            .map(|m| m.is_behind())
            .collect::<Vec<_>>(),
        [true],
        "the stroke and the file being behind commit together"
    );

    lib.edit(id, crate::Selected::Nothing, stroke_at(80.), t(30));
    assert!(
        marks_changes(&changes(&mut lib)).is_empty(),
        "a second stroke writes no state, which is behind already"
    );
    lib.undo(id, t(40));
    assert!(
        lib.pdf_behind(id),
        "an undo is a change the file doesn't have either"
    );

    // Viewing is not editing.
    lib.set_view(id, crate::Viewport::new([5., 6.], 1.5).unwrap());
    lib.pdf_saved(id, seen(r"C:\Docs.pdf", 2));
    assert!(!lib.pdf_behind(id));
    lib.set_view(id, crate::Viewport::new([50., 6.], 1.5).unwrap());
    assert!(
        !lib.pdf_behind(id),
        "moving the view leaves the file as it is"
    );
}

#[test]
fn markups_and_deleted_annotations_put_the_file_behind_until_a_save() {
    let mut lib = empty();
    let Added::New(id) = lib.add_pdf(seen(r"C:\Docs.pdf", 1), false, t(10)) else {
        panic!()
    };
    let markup = crate::Markup::new(
        0,
        crate::MarkupKind::Highlight,
        [1, 2, 3],
        vec![[10., 10., 50., 22.]],
        "words".into(),
    )
    .unwrap();
    let markup_id = markup.id();
    assert!(lib.add_markups(id, vec![markup]));
    assert!(lib.pdf_behind(id));
    assert!(lib.recolor_markup(id, markup_id, [9, 9, 9]));
    assert!(
        !lib.recolor_markup(id, markup_id, [9, 9, 9]),
        "the same colour changes nothing"
    );
    assert!(lib.drop_foreign(id, "0:5:1.0,2.0,3.0,4.0".into()));
    assert!(!lib.drop_foreign(id, "0:5:1.0,2.0,3.0,4.0".into()));

    let saved = seen(r"C:\Docs.pdf", 7);
    assert!(lib.pdf_saved(id, saved.clone()));
    let marks = lib.pdf_marks(id).unwrap();
    assert!(!marks.is_behind());
    assert_eq!(marks.base(), Some(saved.hash), "a save is the new base");
    assert!(
        marks.dropped().is_empty(),
        "the deleted annotation is gone from the file"
    );
    assert_eq!(
        marks.markups().len(),
        1,
        "the markups stay Flumen's to edit"
    );
    assert_eq!(
        lib.pdf(id).unwrap().hash(),
        saved.hash,
        "the note takes the saved bytes"
    );
    assert_eq!(lib.pdf(id).unwrap().path(), r"C:\Docs.pdf");

    assert!(lib.remove_markup(id, markup_id));
    assert!(lib.pdf_behind(id));
    let last = marks_changes(&changes(&mut lib)).pop().unwrap();
    assert!(
        last.markups().is_empty() && last.is_behind(),
        "each change is saved whole"
    );
}

#[test]
fn the_marks_in_a_file_are_taken_only_by_a_note_that_holds_none() {
    let mut lib = empty();
    let Added::New(id) = lib.add_pdf(seen(r"C:\Docs.pdf", 1), false, t(10)) else {
        panic!()
    };
    let hash = ImageHash::from_bytes([1; 32]);
    let make = || {
        let stroke = crate::Stroke::from_stored(
            crate::StrokeId::from_bytes(&[0x42; 16]).unwrap(),
            id,
            crate::InkAnchor::Canvas { origin: [1., 2.] },
            crate::InkWidth::Fine,
            crate::InkColor::Blue,
            1,
            vec![[0., 0.], [3., 4.]],
        )
        .unwrap();
        crate::Document::pdf(id, None, vec![], vec![], vec![stroke]).unwrap()
    };
    let doc = make();
    assert!(lib.take_file_marks(id, doc, vec![], hash));
    assert_eq!(lib.document(id).unwrap().strokes().len(), 1);
    assert!(
        !lib.pdf_behind(id),
        "the file holds what Flumen took from it"
    );
    assert_eq!(lib.pdf_marks(id).unwrap().base(), Some(hash));
    let batch = changes(&mut lib);
    assert!(
        batch.iter().any(|c| matches!(c, Change::Stroke(_))),
        "the taken marks are saved"
    );
    assert!(
        !marks_changes(&batch).last().unwrap().is_behind(),
        "and the last word on the state is that nothing is behind"
    );
    assert_eq!(lib.undo(id, t(20)), None, "taking them made no undo step");

    let again = make();
    assert!(
        !lib.take_file_marks(id, again, vec![], hash),
        "a note that holds marks keeps its own"
    );

    // Opening the file again with the marks it has: nothing to do. With a
    // new hash and nothing behind, the file is the new base.
    let other = ImageHash::from_bytes([3; 32]);
    assert!(lib.pdf_synced(id, other, false));
    assert_eq!(lib.pdf_marks(id).unwrap().base(), Some(other));
}

#[test]
fn a_files_marks_take_fresh_ids_and_keep_what_refers_to_what() {
    use crate::{
        Block, BlockKind, BoxSide, Connection, End, EndAt, GroupId, Head, InkAnchor, LineStyle,
        Look, Marks, OrderKey, Shape, ShapeKind, TextBox, Tint,
    };
    let mut lib = empty();
    let Added::New(id) = lib.add_pdf(seen(r"C:\Docs.pdf", 1), false, t(10)) else {
        panic!()
    };
    let n = |b: u8| [b; 16];
    let group = GroupId::from_bytes(&n(0x60)).unwrap();
    let textbox = TextBox::from_stored(BoxId::from_bytes(&n(0x10)).unwrap(), id, [5., 5.], 200., 1)
        .unwrap()
        .with_group(Some(group));
    let block = Block::from_stored(
        crate::BlockId::from_bytes(&n(0x20)).unwrap(),
        id,
        Some(textbox.id()),
        OrderKey::from_bytes(vec![0x80]).unwrap(),
        BlockKind::Paragraph,
        "note".into(),
        Marks::from_spans("note", &[]).unwrap(),
        None,
    )
    .unwrap();
    let shape = Shape::from_stored(
        crate::ShapeId::from_bytes(&n(0x30)).unwrap(),
        id,
        ShapeKind::Rectangle,
        InkAnchor::Canvas {
            origin: [300., 300.],
        },
        [0., 0.],
        [40., 40.],
        0.,
        Look::default(),
        2,
        Some(group),
    )
    .unwrap();
    let line = Connection::from_stored(
        crate::ConnectionId::from_bytes(&n(0x40)).unwrap(),
        id,
        End::on_box(textbox.id(), BoxSide::Right, Head::None),
        End {
            at: EndAt::Shape {
                shape: shape.id(),
                side: BoxSide::Left,
            },
            head: Head::Arrow,
        },
        Tint::Text,
        "",
        LineStyle::Straight,
        3,
    )
    .unwrap()
    .styled(
        Look::default(),
        InkAnchor::Canvas { origin: [0., 0.] },
        None,
    );
    let doc = crate::Document::pdf(id, None, vec![textbox.clone()], vec![block.clone()], vec![])
        .unwrap()
        .with_shapes(vec![shape.clone()])
        .with_connections(vec![line.clone()]);
    assert!(lib.take_file_marks(id, doc, vec![], ImageHash::from_bytes([1; 32])));
    let held = lib.document(id).unwrap();
    let (b, s, l) = (
        held.boxes().next().unwrap(),
        held.shapes().next().unwrap(),
        held.connections().next().unwrap(),
    );
    assert!(b.id() != textbox.id() && s.id() != shape.id() && l.id() != line.id());
    let (taken_block, _) = held.iter().next().unwrap();
    assert_ne!(taken_block.id(), block.id());
    assert_eq!(
        taken_block.textbox(),
        Some(b.id()),
        "the note's text stays in its box"
    );
    assert_eq!(
        l.from().textbox(),
        Some(b.id()),
        "the line stays on the box"
    );
    assert!(
        matches!(l.to().at, EndAt::Shape { shape, .. } if shape == s.id()),
        "and on the shape"
    );
    assert_eq!(b.group(), s.group(), "the group stays one group");
    assert_ne!(b.group(), Some(group), "under a fresh id");
}

#[test]
fn a_save_clears_only_what_it_wrote_and_marks_made_meanwhile_stay_behind() {
    let mut lib = empty();
    let Added::New(id) = lib.add_pdf(seen(r"C:\Docs.pdf", 1), false, t(10)) else {
        panic!()
    };
    assert!(lib.drop_foreign(id, "0:5:1.0,2.0,3.0,4.0".into()));
    let wrote = lib.pdf_marks(id).unwrap().dropped().clone();
    // Deleted while the save ran.
    assert!(lib.drop_foreign(id, "0:5:9.0,9.0,9.0,9.0".into()));
    assert!(lib.pdf_saved_with(id, seen(r"C:\Docs.pdf", 7), &wrote, false));
    let marks = lib.pdf_marks(id).unwrap();
    assert_eq!(
        marks.dropped().iter().collect::<Vec<_>>(),
        ["0:5:9.0,9.0,9.0,9.0"],
        "the one deleted since goes at the next Save"
    );
    assert!(marks.is_behind(), "so the file is still behind");

    let wrote = marks.dropped().clone();
    assert!(lib.pdf_saved_with(id, seen(r"C:\Docs.pdf", 8), &wrote, true));
    let marks = lib.pdf_marks(id).unwrap();
    assert!(marks.dropped().is_empty());
    assert!(
        marks.is_behind(),
        "marks made while it saved aren't in the file"
    );
    assert_eq!(marks.base(), Some(ImageHash::from_bytes([8; 32])));
}

/// A PDF note with nothing on it, its id, and highlights to put on it, one
/// a page.
fn pdf_and_highlights(pages: u32) -> (Lib, SpaceId, Vec<crate::Markup>) {
    let mut lib = empty();
    let id = lib.add_pdf(seen(r"C:\Docs.pdf", 1), false, t(10)).id();
    let markups = (0..pages)
        .map(|page| {
            crate::Markup::new(
                page,
                crate::MarkupKind::Highlight,
                [1, 2, 3],
                vec![[10., 10., 50., 22.]],
                format!("page {page}"),
            )
            .unwrap()
        })
        .collect();
    (lib, id, markups)
}

fn draw(lib: &mut Lib, id: SpaceId, now: i64) {
    let stroke = crate::Edit::AddStroke {
        anchor: crate::InkAnchor::Canvas { origin: [0., 0.] },
        width: crate::InkWidth::Bold,
        color: crate::InkColor::Blue,
        points: vec![[0., 0.], [40., 12.5]],
    };
    lib.edit(id, crate::Selected::Nothing, stroke, t(now))
        .unwrap();
}

#[test]
fn undo_takes_back_the_last_mark_on_a_pdf_whatever_its_kind() {
    let (mut lib, id, markups) = pdf_and_highlights(1);
    let held = |lib: &Lib| {
        (
            lib.document(id).unwrap().strokes().len(),
            lib.pdf_marks(id).map_or(0, |m| m.markups().len()),
        )
    };
    draw(&mut lib, id, 20);
    assert!(lib.add_markups(id, markups));
    assert_eq!(held(&lib), (1, 1));
    changes(&mut lib);

    assert!(lib.undo(id, t(30)).is_some());
    assert_eq!(held(&lib), (1, 0), "the highlight goes, the drawing stays");
    let saved = marks_changes(&changes(&mut lib)).pop().unwrap();
    assert!(saved.markups().is_empty(), "and that is saved");
    lib.undo(id, t(31)).unwrap();
    assert_eq!(held(&lib), (0, 0), "the drawing is next");
    assert!(lib.undo(id, t(32)).is_none());

    lib.redo(id, t(33)).unwrap();
    lib.redo(id, t(34)).unwrap();
    assert_eq!(held(&lib), (1, 1), "redo puts both back");
    lib.undo(id, t(35)).unwrap();
    draw(&mut lib, id, 40);
    assert!(!lib.has_redo(id), "a new mark ends what redo held");
}

#[test]
fn one_undo_takes_back_a_highlight_over_several_pages() {
    let (mut lib, id, markups) = pdf_and_highlights(4);
    let rest = markups[1..].to_vec();
    lib.add_markups(id, markups[..1].to_vec());
    lib.add_markups(id, rest);
    lib.undo(id, t(20)).unwrap();
    assert_eq!(lib.pdf_marks(id).unwrap().markups(), &markups[..1]);
    lib.redo(id, t(21)).unwrap();
    assert_eq!(
        lib.pdf_marks(id).unwrap().markups(),
        &markups[..],
        "redo puts them back in their order"
    );
}

#[test]
fn undo_brings_back_a_deleted_or_recoloured_highlight_where_it_was() {
    let (mut lib, id, markups) = pdf_and_highlights(3);
    lib.add_markups(id, markups.clone());
    let middle = markups[1].id();
    lib.recolor_markup(id, middle, [9, 9, 9]);
    lib.remove_markup(id, middle);
    lib.undo(id, t(20)).unwrap();
    let marks = lib.pdf_marks(id).unwrap().markups();
    assert_eq!((marks[1].id(), marks[1].color()), (middle, [9, 9, 9]));
    lib.undo(id, t(21)).unwrap();
    assert_eq!(lib.pdf_marks(id).unwrap().markups(), &markups[..]);
    lib.redo(id, t(22)).unwrap();
    lib.redo(id, t(23)).unwrap();
    assert!(lib.pdf_marks(id).unwrap().markup(middle).is_none());
}

#[test]
fn undo_after_a_save_puts_the_file_behind_but_never_names_what_it_took_out() {
    let (mut lib, id, markups) = pdf_and_highlights(1);
    let (gone, kept) = ("0:5:1.0,2.0,3.0,4.0", "0:5:9.0,9.0,9.0,9.0");
    lib.add_markups(id, markups);
    lib.drop_foreign(id, kept.into());
    lib.undo(id, t(20)).unwrap();
    assert!(
        lib.pdf_marks(id).unwrap().dropped().is_empty(),
        "undo brings another app's annotation back"
    );
    lib.redo(id, t(21)).unwrap();
    assert!(lib.pdf_marks(id).unwrap().dropped().contains(kept));
    lib.undo(id, t(22)).unwrap();

    lib.drop_foreign(id, gone.into());
    lib.pdf_saved(id, seen(r"C:\Docs.pdf", 7));
    assert!(!lib.pdf_behind(id));
    lib.undo(id, t(23)).unwrap();
    let marks = lib.pdf_marks(id).unwrap();
    assert!(
        marks.markups().is_empty() && marks.dropped().is_empty(),
        "the annotation is gone from the file, so the highlight is next"
    );
    assert!(marks.is_behind(), "the file still has the highlight");
    assert!(lib.undo(id, t(24)).is_none());
}

#[test]
fn a_hold_with_marks_in_it_is_one_step_and_survives_a_save() {
    let (mut lib, id, markups) = pdf_and_highlights(2);
    let gone = "0:5:1.0,2.0,3.0,4.0";
    lib.drop_foreign(id, gone.into());
    lib.hold_step(id);
    lib.add_markups(id, markups[..1].to_vec());
    draw(&mut lib, id, 20);
    // The step before the hold goes, and the hold still knows its own.
    lib.pdf_saved(id, seen(r"C:\Docs.pdf", 7));
    lib.add_markups(id, markups[1..].to_vec());
    lib.recolor_markup(id, markups[0].id(), [9, 9, 9]);
    lib.release_step(id);
    lib.undo(id, t(30)).unwrap();
    assert!(lib.pdf_marks(id).unwrap().markups().is_empty());
    assert_eq!(lib.document(id).unwrap().strokes().len(), 0);
    assert!(lib.undo(id, t(31)).is_none());
    lib.redo(id, t(32)).unwrap();
    let marks = lib.pdf_marks(id).unwrap().markups();
    assert_eq!((marks.len(), marks[0].color()), (2, [9, 9, 9]));
    assert_eq!(marks[1], markups[1]);
}
