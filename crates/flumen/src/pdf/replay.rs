//! The replay's PDF steps:
//!
//! ```json
//! [
//!   {"at": 0, "pdf": "open", "path": "C:\\sample.pdf", "keep": false},
//!   {"at": 10, "pdf": "answer", "path": "C:\\moved.pdf"},
//!   {"at": 20, "pdf": "drag", "page": 0, "from": [72, 70], "to": [300, 90]}
//! ]
//! ```
//!
//! `open` opens the file as a drop from Explorer does, linked unless `keep`
//! is true, and returns at once; a `wait` on `pdf-ready` waits for the first
//! page. `answer` answers the next PDF picker, from **Open a PDF…** or
//! **Locate…**, without a dialog. `drag` presses the left button at `from`
//! on page `page` of the PDF pane that holds the keys, in points from the
//! page's top-left corner, moves to `to`, and lets go there, as a person
//! selecting text does.

use std::path::PathBuf;

use serde_json::Value;

use crate::platform::PathAnswer;

#[derive(Clone, PartialEq, Debug)]
pub enum PdfStep {
    Open {
        path: PathBuf,
        keep: bool,
    },
    Answer(PathAnswer),
    Drag {
        page: u32,
        from: [f32; 2],
        to: [f32; 2],
    },
}

/// The keys a PDF step may hold besides `at` and `pdf`.
pub const FIELDS: &[&str] = &["path", "keep", "page", "from", "to"];

/// `None` when the step is no PDF step.
pub fn parse(step: &Value) -> Option<Result<PdfStep, String>> {
    let kind = step.get("pdf")?;
    Some(parse_kind(kind, step))
}

fn parse_kind(kind: &Value, step: &Value) -> Result<PdfStep, String> {
    let path = || -> Result<PathBuf, String> {
        step["path"]
            .as_str()
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| "a pdf step needs a path".to_owned())
    };
    let at = |key: &str| -> Result<[f32; 2], String> {
        let pair = step[key]
            .as_array()
            .filter(|a| a.len() == 2)
            .ok_or_else(|| format!("{key} must be [x, y] in points"))?;
        let n = |v: &Value| {
            v.as_f64()
                .map(|v| v as f32)
                .ok_or(format!("{key} holds numbers"))
        };
        Ok([n(&pair[0])?, n(&pair[1])?])
    };
    match kind.as_str() {
        Some("open") => Ok(PdfStep::Open {
            path: path()?,
            keep: match step.get("keep") {
                None => false,
                Some(keep) => keep.as_bool().ok_or("keep must be true or false")?,
            },
        }),
        Some("answer") => Ok(PdfStep::Answer(Ok(path()?))),
        Some("drag") => Ok(PdfStep::Drag {
            page: step["page"].as_u64().ok_or("page must be a whole number")? as u32,
            from: at("from")?,
            to: at("to")?,
        }),
        _ => Err("pdf must be open, answer, or drag".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_steps_parse_and_refuse_what_they_cannot_run() {
        let step = |text: &str| parse(&serde_json::from_str(text).unwrap());
        assert_eq!(
            step(r#"{"pdf": "open", "path": "a.pdf", "keep": true}"#),
            Some(Ok(PdfStep::Open {
                path: "a.pdf".into(),
                keep: true
            }))
        );
        assert_eq!(
            step(r#"{"pdf": "drag", "page": 2, "from": [1, 2], "to": [3.5, 4]}"#),
            Some(Ok(PdfStep::Drag {
                page: 2,
                from: [1., 2.],
                to: [3.5, 4.]
            }))
        );
        assert!(step(r#"{"pdf": "open"}"#).unwrap().is_err());
        assert!(
            step(r#"{"pdf": "drag", "page": 0, "from": [1]}"#)
                .unwrap()
                .is_err()
        );
        assert!(step(r#"{"pdf": "fly"}"#).unwrap().is_err());
        assert_eq!(step(r#"{"key": "a"}"#), None);
    }
}
