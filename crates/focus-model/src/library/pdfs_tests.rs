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
    std::mem::take(&mut lib.sink)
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
        "a PDF note has no document to load"
    );
    let batches = std::mem::take(&mut lib.sink);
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
    assert!(lib.pdf(c).unwrap().is_kept(), "Keep a copy in Focus");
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
    assert!(
        lib.remove_unused_copy(ImageHash::from_bytes([3; 32]))
            .is_err(),
        "an active note still keeps b's copy"
    );
    changes(&mut lib);
    assert_eq!(
        lib.remove_unused_copy(ImageHash::from_bytes([4; 32])),
        Ok(ImageHash::from_bytes([4; 32]))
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
