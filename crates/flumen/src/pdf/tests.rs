//! PDFium through the PDF thread, on PDFs `make` writes. These need the
//! PDFium that `scripts/fetch-pdfium.ps1` fetches beside the tests.

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};

use flumen_store::{PdfStore, hash_bytes};

use super::PdfFiles;
use super::engine::{
    Engine, MAX_PAGE_PIXELS, MAX_SIDE, OpenFailed, PageSize, SKIPPED, page_side, render_size,
};
use super::make;
use super::view::{CACHE_BYTES, PX_PER_PT, page_in_view, plan_wants, typed_page};

/// One PDFium thread for every test: PDFium binds once per process, so a
/// second thread's bind fails while tests run side by side.
pub(super) fn engine() -> Engine {
    static ENGINE: std::sync::OnceLock<Engine> = std::sync::OnceLock::new();
    ENGINE.get_or_init(Engine::start).clone()
}

fn sample(pages: usize) -> Vec<u8> {
    let lines: Vec<make::PageLines> = (1..=pages)
        .map(|n| make::sample_page(n, (n == 2).then_some("zebra")))
        .collect();
    make::pdf(&lines)
}

#[test]
fn a_generated_pdf_opens_renders_and_gives_its_text() {
    let engine = engine();
    let (key, answer) = engine.open(sample(3));
    let pages = answer
        .recv_blocking()
        .unwrap()
        .expect("the generated PDF opens");
    assert_eq!(pages.len(), 3);
    assert!((pages[0].width - 612.).abs() < 0.5 && (pages[0].height - 792.).abs() < 0.5);

    let want = (0, 306);
    let wanted = Arc::new(Mutex::new(HashSet::from([want])));
    let rendered = engine
        .render(key, want, wanted)
        .recv_blocking()
        .unwrap()
        .expect("page 1 renders");
    assert_eq!(rendered.width, 306);
    assert_eq!(rendered.height, 396);
    assert_eq!(rendered.bgra.len(), 306 * 396 * 4);
    assert!(
        rendered.bgra.chunks_exact(4).any(|px| px[0] < 128),
        "the text draws dark on the white page"
    );

    let unwanted = Arc::new(Mutex::new(HashSet::new()));
    assert!(
        engine
            .render(key, (1, 306), unwanted)
            .recv_blocking()
            .unwrap()
            .is_err(),
        "a render nobody wants any more is skipped"
    );

    let chars = engine.text(key, 1, None).recv_blocking().unwrap().unwrap();
    let text: String = chars.iter().map(|c| c.c).collect();
    assert!(text.contains("zebra"), "{text}");
    let z = chars.iter().find(|c| c.c == 'z').unwrap();
    assert!(
        z.has_box() && z.rect[1] < 120.,
        "near the top: {:?}",
        z.rect
    );

    // A page scrolled past before its turn is not read, and one in view is.
    let in_view = Arc::new(Mutex::new(2..3));
    let gone = engine.text(key, 1, Some(in_view.clone()));
    assert_eq!(gone.recv_blocking().unwrap(), Err(SKIPPED.to_owned()));
    let gone = engine.foreign(key, 1, BTreeSet::new(), Some(in_view.clone()));
    assert_eq!(gone.recv_blocking().unwrap().err(), Some(SKIPPED.into()));
    let here = engine.text(key, 2, Some(in_view.clone()));
    assert!(here.recv_blocking().unwrap().is_ok());
    let here = engine.foreign(key, 2, BTreeSet::new(), Some(in_view));
    assert!(here.recv_blocking().unwrap().is_ok());

    let all = engine.all_text(key).recv_blocking().unwrap().unwrap();
    assert_eq!(all.len(), 3);
    assert!(all[1].contains("zebra") && !all[0].contains("zebra"));
    engine.close(key);
}

#[test]
fn a_broken_file_is_refused_with_a_reason_and_the_thread_goes_on() {
    let engine = engine();
    let (_, answer) = engine.open(b"not a pdf at all".to_vec());
    match answer.recv_blocking().unwrap() {
        Err(OpenFailed::Broken(_)) => {}
        other => panic!("refused as broken: {other:?}"),
    }
    let (_, answer) = engine.open(sample(1));
    assert!(
        answer.recv_blocking().unwrap().is_ok(),
        "the next file still opens"
    );
}

#[test]
fn a_render_size_stays_within_the_gpu_limit_and_the_pixel_cap() {
    assert_eq!(render_size(306, 792. / 612.), (306, 396), "a page as asked");
    for (width, aspect) in [
        // 1,000,000 by 1 points at 100% and at 500%, at 150% scaling.
        (2_000_000, 1e-6),
        (10_000_000, 1e-6),
        (1, 1e6),
        (20_000, 792. / 612.),
        // Past where `width * 3` overflowed a u32.
        (u32::MAX, 1.),
        (u32::MAX, 1e-9),
        (u32::MAX, f32::INFINITY),
        (0, f32::NAN),
        (0, 0.),
    ] {
        let (w, h) = render_size(width, aspect);
        assert!(
            (1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h),
            "{width} at {aspect}: {w}x{h}"
        );
        assert!(u64::from(w) * u64::from(h) <= MAX_PAGE_PIXELS);
        assert!(w <= width.max(1), "never wider than asked");
    }
}

#[test]
fn a_zero_height_page_opens_one_point_tall_and_every_side_is_finite() {
    let engine = engine();
    let doc = make::pdf_of_size(&[make::sample_page(1, None)], 612., 0.);
    let (key, answer) = engine.open(doc);
    let sizes = answer
        .recv_blocking()
        .unwrap()
        .expect("the flat page opens");
    engine.close(key);
    // PDFium may stand a page size of its own in for the empty box.
    let height = sizes[0].height;
    assert!(
        height.is_finite() && height >= 1.,
        "the page is {height} tall"
    );
    for side in [0., -5., f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30] {
        let shown = page_side(side);
        assert!(shown.is_finite() && shown >= 1., "{side} shows as {shown}");
    }
}

#[test]
fn a_page_a_million_points_wide_renders_within_the_gpu_limit() {
    let engine = engine();
    let doc = make::pdf_of_size(&[make::sample_page(1, None)], 1_000_000., 1.);
    let (key, answer) = engine.open(doc);
    answer
        .recv_blocking()
        .unwrap()
        .expect("the thin page opens");
    // 100% at 150% scaling, as the view would ask for it.
    let want = (0, 2_000_000);
    let wanted = Arc::new(Mutex::new(HashSet::from([want])));
    let rendered = engine
        .render(key, want, wanted)
        .recv_blocking()
        .unwrap()
        .expect("it renders");
    assert!(rendered.width <= MAX_SIDE && rendered.height <= MAX_SIDE);
    assert_eq!(
        rendered.bgra.len(),
        rendered.width as usize * rendered.height as usize * 4
    );
    engine.close(key);
}

/// What the renders `plan_wants` picks take, in bytes.
fn planned_bytes(pages: &[PageSize], wants: &[(u32, u32)]) -> u64 {
    wants
        .iter()
        .map(|&(ix, width)| {
            let page = pages[ix as usize];
            let (w, h) = render_size(width, page.height / page.width);
            u64::from(w) * u64::from(h) * 4
        })
        .sum()
}

#[test]
fn thin_wide_pages_all_in_view_still_stay_within_the_cache() {
    // A file found in testing: 170 pages of 1,000,000 by 1 points, every one in
    // view at once.
    let thin = vec![
        PageSize {
            width: 1_000_000.,
            height: 1.,
        };
        170
    ];
    for zoom in [1., 5.] {
        let scale = zoom * PX_PER_PT * 1.5;
        let wants = plan_wants(&thin, 0..170, 0..170, scale, CACHE_BYTES);
        assert!(!wants.is_empty());
        assert!(planned_bytes(&thin, &wants) <= CACHE_BYTES as u64);
    }
    // Pages so big at 500% that two don't fit: only the first in view is
    // wanted, and the rest stay blank until a scroll.
    let huge = vec![
        PageSize {
            width: 5_000.,
            height: 5_000.,
        };
        10
    ];
    let wants = plan_wants(&huge, 0..10, 3..5, 5. * PX_PER_PT, CACHE_BYTES);
    assert_eq!(wants.iter().map(|w| w.0).collect::<Vec<_>>(), vec![3]);
    assert!(planned_bytes(&huge, &wants) <= CACHE_BYTES as u64);
}

#[test]
fn the_pages_in_view_are_wanted_first_and_then_the_nearest() {
    let letter = vec![
        PageSize {
            width: 612.,
            height: 792.,
        };
        10
    ];
    let order = |budget| {
        plan_wants(&letter, 0..10, 4..6, PX_PER_PT, budget)
            .into_iter()
            .map(|w| w.0)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(usize::MAX), vec![4, 5, 3, 6, 2, 7, 1, 8, 0, 9]);
    let one = planned_bytes(&letter, &[(0, (612. * PX_PER_PT).round() as u32)]) as usize;
    assert_eq!(order(3 * one), vec![4, 5, 3], "as many as the budget holds");
    assert_eq!(order(1), vec![4], "the first always comes");
}

#[test]
fn the_page_shown_is_the_one_that_fills_most_of_the_view_and_the_ends_are_the_ends() {
    // Five pages of 100 with 10 between them, from 50 down, and 20 under
    // the last.
    let spans: Vec<(f32, f32)> = (0..5).map(|n| (50. + 110. * n as f32, 100.)).collect();
    let whole = 50. + 110. * 5. + 10.;
    let at = |top: f32, view: f32| page_in_view(&spans, top, view, whole);
    assert_eq!(at(0., 120.), Some(0), "the very top is the first page");
    assert_eq!(at(whole - 120., 120.), Some(4), "the very end is the last");
    assert_eq!(at(100., 120.), Some(1), "50 of page 1, then 60 of page 2");
    assert_eq!(at(80., 120.), Some(0), "70 of page 1, then 40 of page 2");
    // Many pages in view at once: the first whole one, but the ends still
    // reach the first and the last.
    assert_eq!(at(0., 400.), Some(0));
    assert_eq!(at(60., 400.), Some(1), "page 1 is cut, page 2 is whole");
    assert_eq!(at(whole - 400., 400.), Some(4));
    assert_eq!(at(0., 2_000.), Some(0), "a PDF that fits shows its first");
    // A view that lies in the room between two pages.
    assert_eq!(at(151., 5.), Some(0));
    assert_eq!(page_in_view(&[], 0., 100., 50.), None);
}

#[test]
fn a_typed_page_outside_the_pdf_is_the_nearest_and_no_number_is_no_page() {
    for (typed, page) in [
        ("27", Some(26)),
        (" 27 ", Some(26)),
        ("1", Some(0)),
        ("300", Some(299)),
        ("301", Some(299)),
        ("99999999999999999999999999", Some(299)),
        ("0", Some(0)),
        ("-5", Some(0)),
        ("+5", Some(4)),
        ("", None),
        ("-", None),
        ("abc", None),
        ("12a", None),
        ("1 2", None),
    ] {
        assert_eq!(typed_page(typed, 300), page, "{typed:?}");
    }
    assert_eq!(typed_page("1", 0), None, "no pages to go to");
}

#[test]
fn a_file_over_the_limit_is_refused_before_it_is_read() {
    assert_eq!(super::MAX_PDF_BYTES, 500 * 1024 * 1024);
    let dir = std::env::temp_dir().join(format!("flumen-pdf-limit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.pdf");
    std::fs::write(&path, [7u8; 100]).unwrap();
    let error = super::read_file_within(&path, 99).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::FileTooLarge);
    let (seen, bytes) = super::read_file_within(&path, 100).unwrap();
    assert_eq!((bytes.len(), seen.size), (100, 100));
    assert_eq!(seen.hash, hash_bytes(&bytes));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_copy_kept_again_before_its_delete_runs_stays() {
    let dir = std::env::temp_dir().join(format!("flumen-pdf-claims-{}", std::process::id()));
    let files = PdfFiles::new(PdfStore::new(dir.join("pdfs")));
    let bytes = b"%PDF the same bytes".to_vec();
    let hash = hash_bytes(&bytes);
    files.0.put(hash, &bytes).unwrap();
    let none = BTreeSet::new();

    // The last note let go of the copy, and its delete waits for the flush.
    // Meanwhile the same bytes are opened with Keep: claimed, and `put`
    // finds the file there and writes nothing.
    let claim = files.1.claim(hash);
    files.0.put(hash, &bytes).unwrap();
    assert!(
        !files.remove_unkept(hash, &none).unwrap(),
        "a keep holds it"
    );
    assert!(files.0.path(hash).exists());

    // The new note names the copy, and then the claim drops.
    let kept = BTreeSet::from([hash]);
    drop(claim);
    assert!(
        !files.remove_unkept(hash, &kept).unwrap(),
        "a note keeps it"
    );
    assert!(files.0.path(hash).exists());

    // Two keeps at once: the copy stays until both are done.
    let a = files.1.claim(hash);
    let b = files.1.claim(hash);
    drop(a);
    assert!(!files.remove_unkept(hash, &none).unwrap());
    drop(b);

    // No note and no keep: now it goes.
    assert!(files.remove_unkept(hash, &none).unwrap());
    assert!(!files.0.path(hash).exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn only_a_test_binary_looks_for_pdfium_outside_its_folder() {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap();
    let paths = super::engine::pdfium_paths();
    assert!(paths.contains(&dir.join(super::engine::LIBRARY)));
    // This test runs from `deps`, so it also looks one up; the app's own
    // build has no such lookup at all.
    assert_eq!(
        paths.contains(&dir.parent().unwrap().join(super::engine::LIBRARY)),
        dir.file_name().is_some_and(|n| n == "deps")
    );
}
