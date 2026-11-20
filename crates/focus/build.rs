//! Puts the PDFium that `scripts/fetch-pdfium.ps1` fetched next to the
//! built exe, so `target\release\focus.exe` and its tests find it the way an
//! installed Focus does. Without it the app still builds and runs, and a PDF
//! shows an error page that names the script.

use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let workspace = manifest
        .ancestors()
        .nth(2)
        .expect("crates/focus sits two folders under the workspace");
    let dll = workspace
        .join("target")
        .join("pdfium")
        .join("bin")
        .join("pdfium.dll");
    println!("cargo:rerun-if-changed={}", dll.display());
    println!("cargo:rerun-if-changed=build.rs");
    // OUT_DIR is target\<profile>\build\focus-<hash>\out.
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("set by cargo"));
    let Some(profile) = out.ancestors().nth(3) else {
        return;
    };
    if !dll.exists() {
        println!(
            "cargo:warning=PDFium is missing, so PDFs won't open. Run scripts/fetch-pdfium.ps1."
        );
        return;
    }
    copy_if_changed(&dll, &profile.join("pdfium.dll"));
}

/// A running Focus holds its copy open, so a copy that fails over an equal
/// file is no failure.
fn copy_if_changed(from: &Path, to: &Path) {
    let same = |a: &Path, b: &Path| match (std::fs::read(a), std::fs::read(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if same(from, to) {
        return;
    }
    if let Err(error) = std::fs::copy(from, to) {
        println!(
            "cargo:warning=could not copy PDFium to {}: {error}",
            to.display()
        );
    }
}
