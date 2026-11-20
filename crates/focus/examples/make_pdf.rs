//! Writes a generated PDF for the PDF checks.
//!
//! cargo run --release -p focus --example make_pdf -- <out.pdf> <pages> [<word>=<page> ...]
//!
//! Each page holds a heading and some lines of text. `<word>=<page>` puts
//! the word on that page, from 1, so a check can find it.

#[path = "../src/pdf/make.rs"]
mod make;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(out), Some(pages)) = (args.next(), args.next()) else {
        eprintln!("usage: make_pdf <out.pdf> <pages> [<word>=<page> ...]");
        std::process::exit(2);
    };
    let pages: usize = pages.parse().unwrap_or_else(|_| {
        eprintln!("make_pdf: pages must be a whole number");
        std::process::exit(2);
    });
    let words: Vec<(String, usize)> = args
        .filter_map(|arg| {
            let (word, page) = arg.split_once('=')?;
            Some((word.to_owned(), page.parse().ok()?))
        })
        .collect();
    let lines: Vec<make::PageLines> = (1..=pages)
        .map(|n| {
            let word = words
                .iter()
                .find(|(_, at)| *at == n)
                .map(|(w, _)| w.as_str());
            make::sample_page(n, word)
        })
        .collect();
    let bytes = make::pdf(&lines);
    std::fs::write(&out, &bytes).unwrap_or_else(|error| {
        eprintln!("make_pdf: {out}: {error}");
        std::process::exit(1);
    });
    println!("make_pdf {out} pages={pages} bytes={}", bytes.len());
}
