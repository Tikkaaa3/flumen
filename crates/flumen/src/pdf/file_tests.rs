//! What Flumen may and may not do to a PDF file it saves into: which
//! annotations are its own, deleting another app's one at a time, what
//! reading a file's payloads may cost, and swapping the new bytes in.
//! These need the `pdfium.dll` that `scripts/fetch-pdfium.ps1` fetches.

use std::collections::BTreeSet;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Arc;

use super::annots::{Foreign, Scanned, may_hold_marks};
use super::make;
use super::view::annotate::write_swapped;

fn engine() -> super::engine::Engine {
    super::tests::engine()
}

/// `base` with an incremental update that appends `objects`.
fn with_objects(base: Vec<u8>, objects: &[(u32, String)]) -> Vec<u8> {
    let text = String::from_utf8_lossy(&base).to_string();
    let prev: usize = text
        .rsplit("startxref\n")
        .next()
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut out = base;
    let mut offs = vec![];
    for (n, body) in objects {
        offs.push((*n, out.len()));
        out.extend_from_slice(format!("{n} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n");
    for (n, off) in &offs {
        out.extend_from_slice(format!("{n} 1\n{off:010} 00000 n \n").as_bytes());
    }
    let size = objects.iter().map(|(n, _)| *n).max().unwrap() + 1;
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n")
            .as_bytes(),
    );
    out
}

fn page_pdf(extra: &str) -> Vec<u8> {
    make::pdf_with(&[make::sample_page(1, None)], 612., 792., extra)
}

fn scan(pdf: &[u8], dropped: &BTreeSet<String>, keep: bool) -> Scanned {
    engine()
        .scan(Arc::new(pdf.to_vec()), dropped.clone(), keep)
        .recv_blocking()
        .unwrap()
        .unwrap()
}

fn write(pdf: &[u8], dropped: &BTreeSet<String>, keep: bool) -> Vec<u8> {
    engine()
        .write(Arc::new(pdf.to_vec()), vec![], dropped.clone(), keep)
        .recv_blocking()
        .unwrap()
        .unwrap()
}

/// The other apps' annotations on the first page of `pdf` as the view
/// lists them, opened without `dropped`.
fn foreign(pdf: &[u8], dropped: &BTreeSet<String>) -> Vec<Foreign> {
    let engine = engine();
    let (key, opened) = engine.open(pdf.to_vec());
    opened.recv_blocking().unwrap().unwrap();
    let (_, found) = engine
        .foreign(key, 0, dropped.clone(), None)
        .recv_blocking()
        .unwrap()
        .unwrap();
    engine.close(key);
    found
}

const TWO_AT_ONE_PLACE: &str = "/Annots [\
    << /Type /Annot /Subtype /Square /Rect [400 600 500 700] /Contents (first) >> \
    << /Type /Annot /Subtype /Square /Rect [400 600 500 700] /Contents (second) >>]";

#[test]
fn two_annotations_at_one_place_are_deleted_one_at_a_time() {
    let pdf = page_pdf(TWO_AT_ONE_PLACE);
    let found = foreign(&pdf, &BTreeSet::new());
    assert_eq!(found.len(), 2);
    assert_ne!(found[0].key, found[1].key, "each has its own key");

    // Deleting the first: the view opens the file without it, and lists the
    // second by the second's key.
    let dropped: BTreeSet<String> = [found[0].key.clone()].into();
    let shown = scan(&pdf, &dropped, false)
        .shown
        .expect("one was taken out");
    let left = foreign(&shown, &dropped);
    assert_eq!(left.len(), 1, "only the deleted one went from the view");
    assert_eq!(left[0].key, found[1].key);
    let saved = write(&pdf, &dropped, false);
    assert_eq!(
        foreign(&saved, &BTreeSet::new()).len(),
        1,
        "the save took out only the one deleted"
    );

    // Deleting the second too, by the key the view listed.
    let both: BTreeSet<String> = [found[0].key.clone(), left[0].key.clone()].into();
    assert!(foreign(&write(&pdf, &both, false), &BTreeSet::new()).is_empty());
}

#[test]
fn one_big_string_many_annotations_name_is_never_copied_into_the_scan() {
    let n = 200;
    let annots: Vec<String> = (0..n)
        .map(|i| {
            format!(
                "<< /Type /Annot /Subtype /Square /Rect [{} 10 {} 20] /FocusMark 7 0 R >>",
                10 + i * 2,
                11 + i * 2
            )
        })
        .collect();
    let base = page_pdf(&format!("/Annots [{}]", annots.join(" ")));
    // Not a payload Flumen wrote, and half a megabyte.
    let pdf = with_objects(base, &[(7, format!("({})", "a".repeat(512 * 1024)))]);
    let t = std::time::Instant::now();
    let scanned = scan(&pdf, &BTreeSet::new(), false);
    let held: usize = scanned.flumen.iter().map(|(_, p)| p.len()).sum();
    assert_eq!(held, 0, "none of them is Flumen's");
    assert!(
        t.elapsed() < std::time::Duration::from_secs(20),
        "reading them stops at the budget: {:?}",
        t.elapsed()
    );
    // None was Flumen's, so a Save keeps every one.
    let saved = write(&pdf, &BTreeSet::new(), false);
    assert_eq!(foreign(&saved, &BTreeSet::new()).len(), n);
}

#[test]
fn a_payload_past_the_size_a_payload_may_have_isnt_flumen_s_and_stays() {
    let big = format!("(focus1\\tstroke\\t{})", "0".repeat(1_200_000));
    let base =
        page_pdf("/Annots [<< /Type /Annot /Subtype /Ink /Rect [10 10 20 20] /FocusMark 7 0 R >>]");
    let pdf = with_objects(base, &[(7, big)]);
    assert!(scan(&pdf, &BTreeSet::new(), false).flumen.is_empty());
    let saved = write(&pdf, &BTreeSet::new(), false);
    assert_eq!(
        foreign(&saved, &BTreeSet::new()).len(),
        1,
        "a Save keeps it"
    );
}

#[test]
fn a_key_spelled_with_a_hex_escape_is_found_by_the_scan_the_write_agrees_with() {
    let pdf = page_pdf(
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [400 600 500 700] \
         /Focus#4Dark (focus1\\tmarkup) /NM (focus-abc) >>]",
    );
    assert!(may_hold_marks(&pdf), "the bytes are read past the escape");
    let scanned = scan(&pdf, &BTreeSet::new(), false);
    assert_eq!(
        scanned.flumen.len(),
        1,
        "the scan finds Flumen's annotation"
    );
    assert!(
        foreign(&scanned.shown.unwrap(), &BTreeSet::new()).is_empty(),
        "the view shows it as Flumen's, not as another app's"
    );
    // A note that took it writes it again, so the write takes it out.
    assert!(foreign(&write(&pdf, &BTreeSet::new(), false), &BTreeSet::new()).is_empty());
}

#[test]
fn only_a_payload_flumen_wrote_makes_an_annotation_flumen_s() {
    // Flumen's name with no payload, and a payload that isn't Flumen's: the
    // scan takes neither, so the write keeps both.
    let pdf = page_pdf(
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /NM (focus-abc) >> \
         << /Type /Annot /Subtype /Square /Rect [60 10 90 50] /FocusMark (someone else's) >>]",
    );
    let scanned = scan(&pdf, &BTreeSet::new(), false);
    assert!(scanned.flumen.is_empty() && scanned.shown.is_none());
    assert_eq!(
        foreign(&write(&pdf, &BTreeSet::new(), false), &BTreeSet::new()).len(),
        2
    );
}

#[test]
fn marks_a_note_couldn_t_take_stay_in_the_file_as_its_own() {
    let pdf = page_pdf(
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [400 600 500 700] \
         /FocusMark (focus1\\tstroke\\tnot a stroke) >>]",
    );
    assert_eq!(scan(&pdf, &BTreeSet::new(), false).flumen.len(), 1);
    // Kept, the view shows it and takes nothing out.
    let kept = scan(&pdf, &BTreeSet::new(), true);
    assert!(kept.flumen.is_empty() && kept.shown.is_none());
    assert_eq!(foreign(&pdf, &BTreeSet::new()).len(), 1);
    // A Save keeps it, as the file's own from then on.
    let saved = write(&pdf, &BTreeSet::new(), true);
    assert_eq!(
        foreign(&saved, &BTreeSet::new()).len(),
        1,
        "the save kept it"
    );
    assert!(
        scan(&saved, &BTreeSet::new(), false).flumen.is_empty(),
        "and a later scan reads it as the file's own"
    );
    // Deleting it, as another app's annotation, still works.
    let key = foreign(&pdf, &BTreeSet::new())[0].key.clone();
    assert!(foreign(&write(&pdf, &[key].into(), true), &BTreeSet::new()).is_empty());
}

#[test]
fn a_duplicated_payload_is_taken_once() {
    use flumen_model::{Document, InkAnchor, InkColor, InkWidth, Stroke};

    use super::engine::PageSize;
    use super::marks::{Pages, decode, encode};
    use crate::editor::Record;
    fn id<K>(n: u8) -> flumen_model::Id<K> {
        let mut bytes = [n; 16];
        bytes[6] = 0x70 | (n & 0x0f);
        bytes[8] = 0x80 | (n & 0x3f);
        flumen_model::Id::from_bytes(&bytes).unwrap()
    }
    let space = id(1);
    let letter = PageSize {
        width: 612.,
        height: 792.,
    };
    let pages = Pages::new(&[letter, letter]);
    let stroke = Stroke::from_stored(
        id(2),
        space,
        InkAnchor::Canvas { origin: [10., 10.] },
        InkWidth::Bold,
        InkColor::Red,
        1,
        vec![[0., 0.], [5., 5.]],
    )
    .unwrap();
    let doc = Document::pdf(space, None, vec![], vec![], vec![stroke]).unwrap();
    let p = encode(Record::Stroke(id(2)), &doc, [0., 0.]).unwrap();
    // The same annotation twice in the file, as another viewer's copy and
    // paste leaves it.
    let mut decoded = decode(&[(0, p.clone()), (0, p)], space, &pages);
    let got = decoded.document(space).expect("the marks make a document");
    assert_eq!(got.strokes().len(), 1);
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("flumen-file-tests-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

// Only Windows lets another app hold a file so that it can't be replaced.
#[cfg(windows)]
#[test]
fn a_swap_over_a_file_another_app_holds_open_fails_whole() {
    let d = dir("held");
    let p = d.join("a.pdf");
    std::fs::write(&p, b"OLD").unwrap();
    // Opened sharing reads only, as a viewer or a virus scanner does.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&p)
        .unwrap();
    assert!(write_swapped(&p, b"NEW NEW").is_err());
    drop(held);
    assert_eq!(std::fs::read(&p).unwrap(), b"OLD");
    assert_eq!(
        std::fs::read_dir(&d).unwrap().count(),
        1,
        "no temporary file"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_swap_over_a_read_only_file_leaves_it_whole_or_writes_it_all() {
    let d = dir("ro");
    let p = d.join("a.pdf");
    std::fs::write(&p, b"OLD").unwrap();
    let mut perm = std::fs::metadata(&p).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&p, perm).unwrap();
    let _ = write_swapped(&p, b"NEW NEW");
    let now = std::fs::read(&p).unwrap();
    assert!(now == b"OLD" || now == b"NEW NEW", "never half: {now:?}");
    assert_eq!(
        std::fs::read_dir(&d).unwrap().count(),
        1,
        "no temporary file"
    );
    let mut perm = std::fs::metadata(&p).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    let _ = std::fs::set_permissions(&p, perm);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_swap_never_writes_through_a_file_planted_at_a_temporary_name() {
    let d = dir("plant");
    let victim = d.join("victim.txt");
    std::fs::write(&victim, b"PRECIOUS").unwrap();
    let p = d.join("a.pdf");
    std::fs::write(&p, b"OLD").unwrap();
    // The name the old swap used, linked to another file.
    let temp = d.join(format!(".a.pdf.flumen-{}.tmp", std::process::id()));
    std::fs::hard_link(&victim, &temp).unwrap();
    write_swapped(&p, b"NEW NEW").unwrap();
    assert_eq!(std::fs::read(&victim).unwrap(), b"PRECIOUS");
    assert_eq!(std::fs::read(&p).unwrap(), b"NEW NEW");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_hard_link_to_the_file_is_the_file() {
    let d = dir("link");
    let p = d.join("a.pdf");
    std::fs::write(&p, b"OLD").unwrap();
    let q = d.join("alias.pdf");
    std::fs::hard_link(&p, &q).unwrap();
    assert!(
        super::same_file(&p, &q),
        "a hard link to the file is the file"
    );
    let other = d.join("other.pdf");
    std::fs::write(&other, b"OLD").unwrap();
    assert!(
        !super::same_file(&p, &other),
        "the same bytes elsewhere are another file"
    );
    assert!(
        super::same_file(&p, &d.join("A.PDF")),
        "another spelling of the path"
    );
    assert!(
        !super::same_file(&p, &d.join("new.pdf")),
        "a file not there yet"
    );
    let _ = std::fs::remove_dir_all(&d);
}
