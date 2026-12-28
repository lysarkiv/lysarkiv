//! Indexes a folder headlessly and reports timings.
//!
//! ```sh
//! cargo run --release -p library-index --example index_folder -- <folder> [work-dir]
//! ```
//!
//! The catalog and thumbnail cache go to `work-dir` (default: a new temp
//! directory, removed afterwards); the folder itself is only read. Runs a
//! cold scan and then a warm rescan.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use library_index::{IndexConfig, IndexEvent, IndexService};

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(folder) = args.next().map(PathBuf::from) else {
        eprintln!("usage: index_folder <folder> [work-dir]");
        std::process::exit(2);
    };
    let (work, temporary) = match args.next() {
        Some(work) => (PathBuf::from(work), false),
        None => (
            std::env::temp_dir().join(format!("lysarkiv-index-folder-{}", std::process::id())),
            true,
        ),
    };
    std::fs::create_dir_all(&work).expect("work dir");
    let work = std::fs::canonicalize(&work).expect("work dir");
    let folder = std::fs::canonicalize(&folder).expect("folder");
    assert!(
        !work.starts_with(&folder),
        "the work dir must not be inside the indexed folder"
    );
    let config = IndexConfig::new(work.join("catalog.sqlite3"), work.join("cache"));
    println!("workers: {}", config.workers);
    let mut service = IndexService::new(config);
    for label in ["cold", "warm"] {
        measure(&mut service, &folder, label);
    }
    drop(service);
    if temporary {
        let _ = std::fs::remove_dir_all(&work);
    }
}

fn measure(service: &mut IndexService, folder: &Path, label: &str) {
    let started = Instant::now();
    service.scan(folder);
    let mut snapshot = None;
    let mut first_row = None;
    let mut first_thumbnail = None;
    let mut tenth_thumbnail = None;
    let mut thumbnails = 0_usize;
    loop {
        let Some(event) = service.next_event(Duration::from_secs(600)) else {
            println!("{label}: timed out");
            return;
        };
        let elapsed = started.elapsed();
        match event {
            IndexEvent::Snapshot { photos, .. } => {
                let with_thumbnails = photos.iter().filter(|p| p.thumbnail.is_some()).count();
                snapshot = Some((elapsed, photos.len(), with_thumbnails));
                if with_thumbnails > 0 {
                    first_thumbnail.get_or_insert(elapsed);
                    if with_thumbnails >= 10 {
                        tenth_thumbnail.get_or_insert(elapsed);
                    }
                }
                if !photos.is_empty() {
                    first_row.get_or_insert(elapsed);
                }
            }
            IndexEvent::Updated { photos, .. } => {
                if !photos.is_empty() {
                    first_row.get_or_insert(elapsed);
                }
                let new = photos
                    .iter()
                    .filter(|photo| photo.thumbnail.is_some())
                    .count();
                if new > 0 && snapshot.is_some_and(|(_, _, cached)| cached == 0) {
                    thumbnails += new;
                    first_thumbnail.get_or_insert(elapsed);
                    if thumbnails >= 10 {
                        tenth_thumbnail.get_or_insert(elapsed);
                    }
                }
            }
            IndexEvent::Finished {
                outcome,
                progress,
                message,
                ..
            } => {
                let total = elapsed.as_secs_f64();
                println!(
                    "{label}: {outcome:?} in {total:.3} s; discovered {}, indexed {} ({} failed); \
                     {:.1} files/s indexed",
                    progress.discovered,
                    progress.indexed,
                    progress.failed,
                    progress.indexed as f64 / total.max(1e-9),
                );
                if let Some((at, rows, cached)) = snapshot {
                    println!("  snapshot: {rows} rows ({cached} with thumbnails) at {at:?}");
                }
                println!(
                    "  first row {first_row:?}, first thumbnail {first_thumbnail:?}, \
                     10th thumbnail {tenth_thumbnail:?}"
                );
                if let Some(message) = message {
                    println!("  message: {message}");
                }
                return;
            }
            IndexEvent::Background { .. }
            | IndexEvent::Added { .. }
            | IndexEvent::SyncIdle { .. }
            | IndexEvent::Import { .. } => {}
        }
    }
}
