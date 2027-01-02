//! Times a JPEG export the way File ▸ Export runs it, through `run_batch`,
//! and prints each photo's stage times. Decode can overlap with the
//! previous photo, so stage times can add up to more than elapsed time.
//! The output goes to a temporary folder that is removed afterwards.
//!
//! `cargo run --release -p render-core --example export_timing -- [--repeat N] [--reuse] FILE...`
//!
//! `--reuse` decodes each photo first, as Develop does when it is open,
//! and gives that decode to the export.
//!
//! Point it at files on a network share to compare with local disk. The
//! first run reads the file from disk or the share; later runs may be
//! served from the file cache.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use develop_settings::DevelopSettings;
use render_core::export::{
    DecodedSource, ExportBatch, ExportJob, ExportOptions, FilenameTemplate, OverwritePolicy,
    run_batch,
};
use render_core::{RenderControl, RenderRequest, develop_source};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1).peekable();
    let mut repeat = 1;
    if args.peek().map(String::as_str) == Some("--repeat") {
        args.next();
        repeat = args.next().ok_or("--repeat needs a number")?.parse()?;
    }
    let reuse = args.peek().map(String::as_str) == Some("--reuse");
    if reuse {
        args.next();
    }
    let files: Vec<PathBuf> = args.map(PathBuf::from).collect();
    if files.is_empty() {
        return Err("usage: export_timing [--repeat N] [--reuse] FILE...".into());
    }
    let edits = RenderRequest::for_settings(&DevelopSettings::default())?.edits;
    let mut decoded = Vec::new();
    for source in &files {
        decoded.push(if reuse {
            let started = Instant::now();
            let source = develop_source(source, edits, &RenderControl::default())?;
            println!("decoded first in {} ms", started.elapsed().as_millis());
            Some(DecodedSource(Arc::new(source)))
        } else {
            None
        });
    }
    let folder = std::env::temp_dir().join(format!("export-timing-{}", std::process::id()));
    // As the app: half the cores, at most four strip workers per photo.
    let cores = std::thread::available_parallelism().map_or(2, NonZeroUsize::get);
    let batch = ExportBatch {
        jobs: files
            .iter()
            .zip(decoded)
            .map(|(source, decoded)| ExportJob {
                source: source.clone(),
                edits,
                descriptive: None,
                culling: None,
                keywords: None,
                naming: None,
                version: None,
                decoded,
            })
            .collect(),
        options: ExportOptions::default(),
        folder: folder.clone(),
        template: FilenameTemplate::default(),
        profile: String::new(),
        policy: OverwritePolicy::Overwrite,
        workers: NonZeroUsize::new((cores / 2).clamp(1, 4)),
        worker_start: None,
    };
    for run in 1..=repeat {
        let started = Instant::now();
        let mut photo_started = Instant::now();
        let summary = run_batch(
            &batch,
            &AtomicBool::new(false),
            |progress| match &progress.exported {
                None if progress.outcome.is_none() => photo_started = Instant::now(),
                None => println!(
                    "run {run}: {}: {:?}",
                    name(&progress.source),
                    progress.outcome
                ),
                Some(exported) => println!(
                    "run {run}: {}: total {} ms: {}",
                    name(&progress.source),
                    photo_started.elapsed().as_millis(),
                    exported.stage_times()
                ),
            },
        );
        println!(
            "run {run}: {} photos written in {} ms",
            summary.written(),
            started.elapsed().as_millis()
        );
    }
    let _ = std::fs::remove_dir_all(&folder);
    Ok(())
}

fn name(path: &std::path::Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}
