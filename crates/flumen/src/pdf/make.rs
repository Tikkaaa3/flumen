//! A small PDF writer for tests and the PDF checks: Letter pages of
//! Helvetica text. It writes exactly what PDFium needs, and nothing a real
//! app would need.

/// One page's lines, top to bottom.
pub type PageLines = Vec<String>;

/// A PDF whose pages hold `pages`' lines, 12-point Helvetica from the top
/// left of a 612 by 792 point page.
pub fn pdf(pages: &[PageLines]) -> Vec<u8> {
    pdf_of_size(pages, 612., 792.)
}

/// The same with pages `width` by `height` points, which may be shapes no
/// real PDF has, to try the renderer on them.
pub fn pdf_of_size(pages: &[PageLines], width: f32, height: f32) -> Vec<u8> {
    pdf_with(pages, width, height, "")
}

/// The same with `extra` added to each page's dictionary, such as a
/// `/Rotate`, a `/CropBox`, or an `/Annots` array of direct annotations.
pub fn pdf_with(pages: &[PageLines], width: f32, height: f32, extra: &str) -> Vec<u8> {
    let mut objects: Vec<String> = vec![];
    // 1 catalog, 2 pages, 3 font, then a page and its content per page.
    let kids: Vec<String> = (0..pages.len())
        .map(|n| format!("{} 0 R", 4 + 2 * n))
        .collect();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        pages.len()
    ));
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    for (n, lines) in pages.iter().enumerate() {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] \
             /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R {extra} >>",
            5 + 2 * n
        ));
        let mut stream = String::from("BT /F1 12 Tf 16 TL 72 720 Td\n");
        for line in lines {
            stream.push_str(&format!("({}) Tj T*\n", escape(line)));
        }
        stream.push_str("ET\n");
        objects.push(format!(
            "<< /Length {} >>\nstream\n{stream}endstream",
            stream.len()
        ));
    }
    let mut out = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = vec![];
    for (n, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", n + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// Text for a PDF string: ASCII only, with `(`, `)`, and `\` escaped.
fn escape(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c
            } else {
                '?'
            }
        })
        .flat_map(|c| match c {
            '(' | ')' | '\\' => vec!['\\', c],
            c => vec![c],
        })
        .collect()
}

/// Page `n` (from 1) of a generated document: a heading and some lines,
/// with `word` on the third line, so a search can find the page.
pub fn sample_page(n: usize, word: Option<&str>) -> PageLines {
    let mut lines = vec![
        format!("Page {n} of the sample"),
        String::new(),
        format!(
            "The quick brown fox jumps over the lazy dog {}.",
            word.unwrap_or("again")
        ),
    ];
    for k in 0..30 {
        lines.push(format!(
            "Line {k} of page {n}: reading on a screen is easier with clear type."
        ));
    }
    lines
}
