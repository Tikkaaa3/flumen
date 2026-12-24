//! Writing marks into a PDF and reading them back, on PDFs `make` writes.
//! These need the `pdfium.dll` that `scripts/fetch-pdfium.ps1` fetches.

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};

use super::annots::{Annot, Kind, PageFrame, Paint, may_hold_marks, subtype};
use super::engine::{Engine, Rendered};
use super::make;

fn engine() -> Engine {
    super::tests::engine()
}

/// A page with another app's square at 400..500, 600..700 in PDF units.
const FOREIGN: &str = "/Annots [<< /Type /Annot /Subtype /Square /Rect [400 600 500 700] \
                       /C [0 0.6 0] /NM (other-app) /Contents (theirs) >>]";

fn page_pdf(extra: &str) -> Vec<u8> {
    make::pdf_with(&[make::sample_page(1, None)], 612., 792., extra)
}

fn annot(kind: Kind, color: [u8; 3], opacity: f32, paints: Vec<Paint>, payload: &str) -> Annot {
    Annot {
        page: 0,
        kind,
        color,
        opacity,
        paints,
        contents: payload.to_owned(),
        payload: format!("focus1\t{payload}"),
        name: format!("focus-{payload}"),
    }
}

fn every_kind() -> Vec<Annot> {
    let red = [0xd0, 0x10, 0x10];
    let blue = [0x10, 0x30, 0xd0];
    let ink: Vec<[f32; 2]> = (0..20).map(|n| [60. + n as f32 * 5., 100.]).collect();
    let ring = vec![[300., 80.], [380., 80.], [380., 160.], [300., 160.]];
    vec![
        annot(
            Kind::Ink(ink.clone()),
            red,
            1.,
            vec![Paint::Line {
                points: ink,
                width: 6.,
                color: red,
            }],
            "ink",
        ),
        annot(
            Kind::Square,
            blue,
            1.,
            vec![
                Paint::Fill {
                    ring: ring.clone(),
                    color: blue,
                },
                Paint::Line {
                    points: ring,
                    width: 2.,
                    color: blue,
                },
            ],
            "square",
        ),
        annot(
            Kind::PolyLine,
            red,
            0.5,
            vec![Paint::Line {
                points: vec![[60., 300.], [200., 300.]],
                width: 8.,
                color: red,
            }],
            "line",
        ),
        annot(
            Kind::Note {
                lines: vec!["Typed note".into(), "second line".into()],
                size: 14.,
                at: [60., 400.],
            },
            [0x10, 0x10, 0x10],
            1.,
            vec![],
            "note",
        ),
        annot(
            Kind::Highlight(vec![[72., 708., 300., 724.]]),
            [0xff, 0xd4, 0x00],
            0.4,
            vec![],
            "highlight",
        ),
    ]
}

fn render(bytes: Vec<u8>, width: u32) -> Rendered {
    let engine = engine();
    let (key, answer) = engine.open(bytes);
    answer.recv_blocking().unwrap().expect("the file opens");
    let want = (0, width);
    let wanted = Arc::new(Mutex::new(HashSet::from([want])));
    let rendered = engine
        .render(key, want, wanted)
        .recv_blocking()
        .unwrap()
        .expect("the page renders");
    engine.close(key);
    rendered
}

/// The pixel at a place on the shown page, as RGB, at one pixel a point.
/// The render's bytes are in the order GPUI's images take, blue first.
fn pixel(r: &Rendered, [x, y]: [f32; 2]) -> [u8; 3] {
    let at = (y as usize * r.width as usize + x as usize) * 4;
    [r.bgra[at + 2], r.bgra[at + 1], r.bgra[at]]
}

fn foreign_of(bytes: Vec<u8>) -> Vec<super::annots::Foreign> {
    let engine = engine();
    let (key, answer) = engine.open(bytes);
    answer.recv_blocking().unwrap().expect("the file opens");
    let (_, foreign) = engine
        .foreign(key, 0, BTreeSet::new(), None)
        .recv_blocking()
        .unwrap()
        .unwrap();
    engine.close(key);
    foreign
}

#[test]
fn a_page_frame_maps_both_ways_on_every_turn_and_crop() {
    let bbox = [10., 20., 410., 620.];
    for turns in 0..4 {
        let frame = PageFrame { bbox, turns };
        for p in [[0., 0.], [33., 77.], [123.5, 300.25]] {
            let back = frame.to_shown(frame.to_pdf(p));
            assert!(
                (back[0] - p[0]).abs() < 1e-3 && (back[1] - p[1]).abs() < 1e-3,
                "turns {turns}: {p:?} came back as {back:?}"
            );
        }
    }
    let upright = PageFrame { bbox, turns: 0 };
    assert_eq!(
        upright.to_pdf([0., 0.]),
        [10., 620.],
        "the shown top-left is the box's"
    );
    assert_eq!(upright.shown_size(), [400., 600.]);
    let turned = PageFrame { bbox, turns: 1 };
    assert_eq!(turned.shown_size(), [600., 400.]);
    assert_eq!(
        turned.to_pdf([0., 0.]),
        [10., 20.],
        "a quarter turn clockwise puts the box's bottom-left at the top-left"
    );
    assert_eq!(turned.to_pdf([600., 0.]), [10., 620.]);
    let upside = PageFrame { bbox, turns: 2 };
    assert_eq!(upside.to_pdf([0., 0.]), [410., 20.]);
    let left = PageFrame { bbox, turns: 3 };
    assert_eq!(left.to_pdf([0., 0.]), [410., 620.]);
    assert_eq!(
        upright.rect_to_pdf([0., 0., 100., 50.]),
        [10., 570., 110., 620.],
        "a shown box becomes a rect of the page's own units"
    );
}

#[test]
fn every_kind_writes_reads_back_as_focus_s_own_and_draws_without_focus() {
    let engine = engine();
    let original = page_pdf(FOREIGN);
    let written = engine
        .write(
            Arc::new(original.clone()),
            every_kind(),
            BTreeSet::new(),
            false,
        )
        .recv_blocking()
        .unwrap()
        .expect("the marks write");
    assert!(may_hold_marks(&written));
    assert!(!may_hold_marks(&original));

    let scanned = engine
        .scan(Arc::new(written.clone()), BTreeSet::new(), false)
        .recv_blocking()
        .unwrap()
        .unwrap();
    let mut payloads: Vec<&str> = scanned
        .flumen
        .iter()
        .map(|(_, p)| p.trim_start_matches("focus1\t"))
        .collect();
    payloads.sort();
    assert_eq!(
        payloads,
        ["highlight", "ink", "line", "note", "square"],
        "each mark comes back as Flumen's own"
    );
    assert!(scanned.flumen.iter().all(|(page, _)| *page == 0));

    // The bytes to show hold the other app's square and nothing of Flumen's.
    let shown = scanned.shown.expect("Flumen's marks were taken out");
    assert!(!may_hold_marks(&shown));
    let foreign = foreign_of(shown);
    assert_eq!(foreign.len(), 1, "the other app's annotation stays");
    assert_eq!(foreign[0].subtype, subtype::SQUARE);
    let r = foreign[0].rect;
    assert!(
        (r[0] - 400.).abs() < 0.5 && (r[1] - 92.).abs() < 0.5,
        "its box shows from the page's top-left: {r:?}"
    );

    // PDFium alone, with nothing of Flumen's, draws each from its appearance.
    let page = render(written.clone(), 612);
    let ink = pixel(&page, [100., 100.]);
    assert!(
        ink[0] > 150 && ink[1] < 90 && ink[2] < 90,
        "the ink is red: {ink:?}"
    );
    let square = pixel(&page, [340., 120.]);
    assert!(
        square[2] > 150 && square[0] < 90,
        "the square is filled blue: {square:?}"
    );
    let line = pixel(&page, [130., 300.]);
    assert!(
        line[0] > 200 && line[1] > 90 && line[1] < 200,
        "the half see-through line is pink, red over white: {line:?}"
    );
    let note_ink = (60..200)
        .flat_map(|x| (400..420).map(move |y| (x, y)))
        .filter(|&(x, y)| pixel(&page, [x as f32, y as f32])[0] < 100)
        .count();
    assert!(
        note_ink > 30,
        "the note's text draws: {note_ink} dark pixels"
    );
    let highlight = (72..300)
        .map(|x| pixel(&page, [x as f32, 714.]))
        .filter(|p| p[0] > 200 && p[1] > 180 && p[2] < 170)
        .count();
    assert!(
        highlight > 50,
        "the highlight tints its line yellow: {highlight}"
    );
    let theirs = (396..405)
        .map(|x| pixel(&page, [x as f32, 150.]))
        .filter(|p| u16::from(p[1]) > u16::from(p[0]) + 20)
        .count();
    assert!(
        theirs > 0,
        "the other app's square's green border still draws"
    );
}

#[test]
fn saving_again_replaces_flumen_s_marks_and_keeps_the_other_app_s() {
    let engine = engine();
    let first = engine
        .write(
            Arc::new(page_pdf(FOREIGN)),
            every_kind(),
            BTreeSet::new(),
            false,
        )
        .recv_blocking()
        .unwrap()
        .unwrap();
    let only_ink: Vec<Annot> = every_kind().into_iter().take(1).collect();
    let second = engine
        .write(Arc::new(first), only_ink, BTreeSet::new(), false)
        .recv_blocking()
        .unwrap()
        .unwrap();
    let scanned = engine
        .scan(Arc::new(second), BTreeSet::new(), false)
        .recv_blocking()
        .unwrap()
        .unwrap();
    assert_eq!(scanned.flumen, vec![(0, "focus1\tink".to_owned())]);
    assert_eq!(foreign_of(scanned.shown.unwrap()).len(), 1);
}

#[test]
fn a_deleted_annotation_of_another_app_goes_from_the_view_and_the_save() {
    let engine = engine();
    let original = page_pdf(FOREIGN);
    let key = foreign_of(original.clone())[0].key.clone();
    let dropped = BTreeSet::from([key]);
    let scanned = engine
        .scan(Arc::new(original.clone()), dropped.clone(), false)
        .recv_blocking()
        .unwrap()
        .unwrap();
    assert!(scanned.flumen.is_empty());
    assert!(
        foreign_of(scanned.shown.expect("it was taken out")).is_empty(),
        "the view no longer shows it"
    );
    let saved = engine
        .write(Arc::new(original), vec![], dropped, false)
        .recv_blocking()
        .unwrap()
        .unwrap();
    assert!(foreign_of(saved).is_empty(), "the save leaves it out");
}

#[test]
fn marks_land_where_they_show_on_a_turned_and_cropped_page() {
    let engine = engine();
    // A quarter turn clockwise, cropped 50 points in on every side, so it
    // shows 692 wide and 512 tall.
    let original = page_pdf("/Rotate 90 /CropBox [50 50 562 742]");
    let ring = vec![[600., 40.], [660., 40.], [660., 90.], [600., 90.]];
    let green = [0x10, 0xb0, 0x30];
    let mark = annot(
        Kind::Square,
        green,
        1.,
        vec![Paint::Fill { ring, color: green }],
        "turned",
    );
    let written = engine
        .write(Arc::new(original), vec![mark], BTreeSet::new(), false)
        .recv_blocking()
        .unwrap()
        .unwrap();
    let (key, answer) = engine.open(written.clone());
    let sizes = answer.recv_blocking().unwrap().unwrap();
    engine.close(key);
    assert!(
        (sizes[0].width - 692.).abs() < 0.5 && (sizes[0].height - 512.).abs() < 0.5,
        "the page shows turned and cropped: {:?}",
        sizes[0]
    );
    let page = render(written, 692);
    let inside = pixel(&page, [630., 65.]);
    assert!(
        inside[1] > 150 && inside[0] < 90,
        "the fill is where it was drawn: {inside:?}"
    );
    let outside = pixel(&page, [630., 480.]);
    assert!(
        outside[1] > 200 && outside[0] > 200,
        "and nowhere else: {outside:?}"
    );
}

#[test]
fn a_typed_note_helvetica_cannot_spell_embeds_a_font_that_draws_it() {
    let engine = engine();
    let note = |lines: &[&str], payload: &str| {
        annot(
            Kind::Note {
                lines: lines.iter().map(|l| (*l).to_owned()).collect(),
                size: 14.,
                at: [60., 400.],
            },
            [0x10, 0x10, 0x10],
            1.,
            vec![],
            payload,
        )
    };
    let write = |marks: Vec<Annot>| {
        engine
            .write(Arc::new(page_pdf("")), marks, BTreeSet::new(), false)
            .recv_blocking()
            .unwrap()
            .expect("the note writes")
    };
    let embeds = |bytes: &[u8]| bytes.windows(10).any(|w| w == b"/FontFile2");
    let latin = write(vec![note(&["Caf\u{e9} cr\u{e8}me"], "latin")]);
    assert!(!embeds(&latin), "Helvetica spells Latin-1 and adds no font");

    let greek = write(vec![
        note(
            &["\u{3b3}\u{3b5}\u{3b9}\u{3ac} \u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}"],
            "one",
        ),
        note(
            &["\u{3b4}\u{3b5}\u{3cd}\u{3c4}\u{3b5}\u{3c1}\u{3bf}"],
            "two",
        ),
    ]);
    let fonts = greek.windows(10).filter(|w| *w == b"/FontFile2").count();
    assert_eq!(
        fonts, 1,
        "Greek and Cyrillic embed one font, once for both notes"
    );
    let page = render(greek, 612);
    let note_ink = (60..200)
        .flat_map(|x| (400..420).map(move |y| (x, y)))
        .filter(|&(x, y)| pixel(&page, [x as f32, y as f32])[0] < 100)
        .count();
    assert!(
        note_ink > 30,
        "the Greek text draws: {note_ink} dark pixels"
    );
}

/// The list names files of the system, and no build would miss one.
#[cfg(target_os = "macos")]
#[test]
fn a_mac_has_a_font_for_the_scripts_people_type() {
    use crate::platform::{NOTE_FONTS, fonts_dir};
    let spells = |text: &str| {
        NOTE_FONTS.into_iter().find(|name| {
            let data = std::fs::read(fonts_dir().join(name)).expect("a font of the system");
            super::annots::font_spells(&data, text)
        })
    };
    for (text, font) in [
        (
            "\u{3b3}\u{3b5}\u{3b9}\u{3ac} \u{43f}\u{440}",
            "Supplemental/Arial.ttf",
        ),
        (
            "\u{11f}\u{131}\u{15f} \u{17b}\u{f3}\u{142}\u{107}",
            "Supplemental/Arial.ttf",
        ),
        (
            "\u{627}\u{644}\u{639}\u{631}\u{628}",
            "Supplemental/Arial.ttf",
        ),
        ("\u{e44}\u{e17}\u{e22}", "Supplemental/Tahoma.ttf"),
        ("\u{d55c}\u{ad6d}\u{c5b4}", "Supplemental/AppleGothic.ttf"),
        (
            "\u{65e5}\u{672c}\u{8a9e}\u{306e}",
            "Supplemental/AppleGothic.ttf",
        ),
        ("\u{4e2d}\u{6587}\u{8fd9}", "Supplemental/Arial Unicode.ttf"),
        (
            "\u{939}\u{93f}\u{928}\u{94d}\u{926}\u{940}",
            "Supplemental/Arial Unicode.ttf",
        ),
    ] {
        assert_eq!(spells(text), Some(font), "{text}");
    }
}
