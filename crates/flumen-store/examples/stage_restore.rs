//! Readies a restore without starting the app: validates a backup zip with
//! the same code Settings uses, extracts it beside the data folder, and
//! writes the marker the next launch finishes.
//!
//! cargo run --release -p flumen-store --example stage_restore -- <zip> <data-dir>
//!
//! Prints `restore-info spaces=<n> images=<n> created_at=<ms>` on success, so
//! a check can stage a pending restore and then kill the launch that
//! completes it.

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(zip), Some(dir)) = (args.next(), args.next()) else {
        eprintln!("usage: stage_restore <zip> <data-dir>");
        std::process::exit(2);
    };
    match flumen_store::prepare_restore(&PathBuf::from(zip), &PathBuf::from(dir)) {
        Ok(info) => println!(
            "restore-info spaces={} images={} created_at={}",
            info.spaces,
            info.images,
            info.created_at.as_millis()
        ),
        Err(error) => {
            eprintln!("stage_restore: {error:?}");
            std::process::exit(1);
        }
    }
}
