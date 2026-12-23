//! Renders a PDF's pages with PDFium alone, annotations drawn from their
//! own appearance streams, as another viewer shows them, and lists each
//! page's annotations. The PDF checks use it to see what Flumen saved.
//!
//! cargo run --release -p flumen --example render_pdf -- <in.pdf> <out-prefix> [<width>]
//!
//! Writes `<out-prefix>-<page>.png` for each page, from 1, at `width`
//! pixels, 1200 by default, and prints `annot page=<n> type=<subtype>
//! flumen=<bool>` for each annotation and `pages=<n>` at the end.

use pdfium_render::prelude::*;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(prefix)) = (args.next(), args.next()) else {
        eprintln!("usage: render_pdf <in.pdf> <out-prefix> [<width>]");
        std::process::exit(2);
    };
    let width: i32 = args.next().and_then(|w| w.parse().ok()).unwrap_or(1200);
    let library = match cfg!(windows) {
        true => "pdfium.dll",
        false => "libpdfium.dylib",
    };
    let exe = std::env::current_exe().expect("the example's path");
    let dll = exe
        .ancestors()
        .skip(1)
        .take(3)
        .map(|dir| dir.join(library))
        .find(|path| path.exists())
        .unwrap_or_else(|| {
            eprintln!("render_pdf: no {library} beside the build");
            std::process::exit(1);
        });
    let pdfium = Pdfium::new(Pdfium::bind_to_library(&dll).unwrap_or_else(|e| {
        eprintln!("render_pdf: {e:?}");
        std::process::exit(1);
    }));
    let bytes = std::fs::read(&input).unwrap_or_else(|e| {
        eprintln!("render_pdf: {input}: {e}");
        std::process::exit(1);
    });
    let marker = b"/FocusMark";
    let doc = pdfium
        .load_pdf_from_byte_vec(bytes, None)
        .unwrap_or_else(|e| {
            eprintln!("render_pdf: {e:?}");
            std::process::exit(1);
        });
    let mut count = 0;
    for (n, page) in doc.pages().iter().enumerate() {
        for annot in page.annotations().iter() {
            let ours = annot.name().is_some_and(|name| name.starts_with("focus-"));
            println!(
                "annot page={} type={:?} flumen={ours}",
                n + 1,
                annot.annotation_type()
            );
        }
        let config = PdfRenderConfig::new()
            .set_target_width(width)
            .render_annotations(true)
            .set_clear_color(PdfColor::WHITE);
        let bitmap = page.render_with_config(&config).unwrap_or_else(|e| {
            eprintln!("render_pdf: page {}: {e:?}", n + 1);
            std::process::exit(1);
        });
        let (w, h) = (bitmap.width() as u32, bitmap.height() as u32);
        let raw = bitmap.as_raw_bytes();
        let stride = raw.len() / h.max(1) as usize;
        // The bytes come red first, as the app's renders take them.
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h as usize {
            rgba.extend_from_slice(&raw[y * stride..y * stride + w as usize * 4]);
        }
        let image = image::RgbaImage::from_raw(w, h, rgba).expect("a whole bitmap");
        let out = format!("{prefix}-{}.png", n + 1);
        image::DynamicImage::ImageRgba8(image)
            .into_rgb8()
            .save(&out)
            .unwrap_or_else(|e| {
                eprintln!("render_pdf: {out}: {e}");
                std::process::exit(1);
            });
        count += 1;
    }
    let _ = marker;
    println!("pages={count}");
}
