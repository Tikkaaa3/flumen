//! Gives a test data folder the Google sign-in from
//! `FLUMEN_GOOGLE_TEST_REFRESH_TOKEN`, or takes it away, for
//! `scripts/check-google.ps1`. A release build's UI never does this.
//!   google_seed <data-dir>
//!   google_seed <data-dir> --remove

use std::path::PathBuf;

use flumen_calendar::google::credential;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(dir) = args.next().map(PathBuf::from) else {
        eprintln!("google_seed <data-dir> [--remove]");
        std::process::exit(2);
    };
    let target = credential::target(&dir);
    if args.next().as_deref() == Some("--remove") {
        credential::delete(&target).unwrap_or_else(|e| {
            eprintln!("google_seed: {e}");
            std::process::exit(1);
        });
        println!("removed the sign-in of {}", dir.display());
        return;
    }
    let Some(token) = std::env::var("FLUMEN_GOOGLE_TEST_REFRESH_TOKEN")
        .or_else(|_| std::env::var("FOCUS_GOOGLE_TEST_REFRESH_TOKEN"))
        .ok()
        .filter(|t| !t.is_empty())
    else {
        eprintln!("google_seed: FLUMEN_GOOGLE_TEST_REFRESH_TOKEN is not set");
        std::process::exit(2);
    };
    credential::save(&target, &token).unwrap_or_else(|e| {
        eprintln!("google_seed: {e}");
        std::process::exit(1);
    });
    println!("seeded the sign-in of {}", dir.display());
}
