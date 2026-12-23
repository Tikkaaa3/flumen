//! Puts the PDFium that `scripts/fetch-pdfium.ps1` fetched (on a Mac
//! `scripts/fetch-pdfium.sh`) next to the built exe, so
//! `target\release\flumen.exe` and its tests find it the way an installed
//! Flumen does. Without it the app still builds and runs, and a PDF shows an
//! error page that names the script.
//!
//! On Windows it also compiles the four app icons in `assets` as icon
//! resources `1` to `4` and links them into the `flumen` binary. Resource
//! `1`, the light icon, supplies Explorer, shortcuts, the `.pdf`
//! Open-with entry, and GPUI's window class icon.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let workspace = manifest
        .ancestors()
        .nth(2)
        .expect("crates/flumen sits two folders under the workspace");
    let mac = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    let (folder, library, script) = match mac {
        true => ("lib", "libpdfium.dylib", "fetch-pdfium.sh"),
        false => ("bin", "pdfium.dll", "fetch-pdfium.ps1"),
    };
    let dll = workspace
        .join("target")
        .join("pdfium")
        .join(folder)
        .join(library);
    println!("cargo:rerun-if-changed={}", dll.display());
    println!("cargo:rerun-if-changed=build.rs");
    // OUT_DIR is target\<profile>\build\flumen-<hash>\out.
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("set by cargo"));
    embed_windows_icon(&manifest, &out);
    let Some(profile) = out.ancestors().nth(3) else {
        return;
    };
    if !dll.exists() {
        println!("cargo:warning=PDFium is missing, so PDFs won't open. Run scripts/{script}.");
        return;
    }
    copy_if_changed(&dll, &profile.join(library));
}

/// White and midnight tiles for each accent group, in resource ID order.
/// `platform::set_window_icon` and the shortcut sync pick one by the
/// Light/Dark and Accent settings, as `Theme::icon_index` says.
const ICONS: [&str; 4] = [
    "flumen.ico",
    "flumen-dark.ico",
    "flumen-blue.ico",
    "flumen-blue-dark.ico",
];

/// Compiles `ICONS` into a Win32 resource object and links it into the
/// `flumen` binary. Resource ID `1` is Explorer's default icon
/// (`flumen.exe,0`) and the ID GPUI loads for its window class.
fn embed_windows_icon(manifest: &Path, out: &Path) {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icons: Vec<PathBuf> = ICONS
        .iter()
        .map(|name| manifest.join("assets").join(name))
        .collect();
    for icon in &icons {
        println!("cargo:rerun-if-changed={}", icon.display());
    }
    if let Some(missing) = icons.iter().find(|icon| !icon.exists()) {
        println!("cargo:warning=missing app icon at {}", missing.display());
        return;
    }
    let Some((rc, is_llvm)) = find_resource_compiler() else {
        println!("cargo:warning=rc.exe not found; building flumen.exe without embedded icon");
        return;
    };
    let rc_path = out.join("flumen.rc");
    let res_path = out.join("flumen.res");
    let rc_source: String = icons
        .iter()
        .enumerate()
        .map(|(k, icon)| {
            let escaped = icon.to_string_lossy().replace('\\', "/");
            format!("{} ICON \"{escaped}\"\n", k + 1)
        })
        .collect();
    if let Err(error) = std::fs::write(&rc_path, rc_source) {
        println!(
            "cargo:warning=could not write {}: {error}",
            rc_path.display()
        );
        return;
    }
    let mut cmd = Command::new(&rc);
    if !is_llvm {
        cmd.arg("/nologo");
    }
    cmd.arg("/fo").arg(&res_path).arg(&rc_path);
    match cmd.output() {
        Ok(output) if output.status.success() && res_path.exists() => {
            println!("cargo:rustc-link-arg-bin=flumen={}", res_path.display());
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            println!(
                "cargo:warning=resource compiler failed ({}): {} {}",
                rc.display(),
                stdout.trim(),
                stderr.trim()
            );
        }
        Err(error) => {
            println!(
                "cargo:warning=could not run resource compiler {}: {error}",
                rc.display()
            );
        }
    }
}

/// Finds Windows' `rc.exe` (on `PATH` or inside the Windows 10/11 SDK) or
/// `llvm-rc.exe`. Returns `(path, is_llvm)`.
fn find_resource_compiler() -> Option<(PathBuf, bool)> {
    if let Some(found) = on_path("rc.exe") {
        return Some((found, false));
    }
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };
    let mut roots = Vec::new();
    if let Some(sdk) = std::env::var_os("WindowsSdkDir") {
        roots.push(PathBuf::from(sdk).join("bin"));
    }
    if let Some(pf86) = std::env::var_os("ProgramFiles(x86)") {
        roots.push(
            PathBuf::from(pf86)
                .join("Windows Kits")
                .join("10")
                .join("bin"),
        );
    }
    for root in roots {
        if let Ok(entries) = std::fs::read_dir(&root) {
            let mut versions: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            versions.sort();
            for dir in versions.into_iter().rev() {
                let candidate = dir.join(arch).join("rc.exe");
                if candidate.is_file() {
                    return Some((candidate, false));
                }
            }
        }
    }
    on_path("llvm-rc.exe").map(|p| (p, true))
}

fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// A running Flumen holds its copy open, so a copy that fails over an equal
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
