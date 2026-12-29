//! Times an export while a real foreground scan reads another folder, as
//! when a person exports a photo during a scan of the same network share.
//!
//! ```sh
//! cargo run --release -p library-index --example export_under_scan -- \
//!     [--scan FOLDER | --no-scan] [--export-qos utility|default] [--io-important] \
//!     [--runs N] FILE
//! ```
//!
//! The scan runs [`IndexService::scan`] over `FOLDER` with a new catalog
//! and cache in a temporary folder (removed afterwards); originals are only
//! read. Once it is indexing, `FILE` is exported `N` times (default 3)
//! through `render_core::export::run_batch`, a few seconds apart, with the
//! strip workers at utility priority as the desktop runs them. Pick
//! `FOLDER` so it does not hold `FILE`.
//!
//! - `--export-qos` sets the exporting thread's class (decode, metadata,
//!   encode and write run on it). The desktop uses `utility`.
//! - `--io-important` also asks for important I/O on that thread
//!   (`setiopolicy_np`), leaving its CPU class alone.
//!
//! Each run prints the export's stage times and how many files the scan
//! indexed during it and in the same time just before.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use develop_settings::DevelopSettings;
use library_index::{IndexConfig, IndexEvent, IndexService};
use render_core::RenderRequest;
use render_core::export::{
    ExportBatch, ExportJob, ExportOptions, FilenameTemplate, OverwritePolicy, run_batch,
};

const GAP: Duration = Duration::from_secs(4);

struct Options {
    scan: Option<PathBuf>,
    default_qos: bool,
    io_important: bool,
    runs: u32,
    file: PathBuf,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = parse()?;
    println!("pid {}", std::process::id());
    let work = std::env::temp_dir().join(format!("export-under-scan-{}", std::process::id()));
    std::fs::create_dir_all(&work)?;
    let result = measure(&options, &work);
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn parse() -> Result<Options, Box<dyn std::error::Error>> {
    let usage = "usage: export_under_scan [--scan FOLDER | --no-scan] \
                 [--export-qos utility|default] [--io-important] [--runs N] FILE";
    let mut scan = None;
    let mut no_scan = false;
    let mut default_qos = false;
    let mut io_important = false;
    let mut runs = 3;
    let mut file = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--scan" => scan = Some(PathBuf::from(args.next().ok_or(usage)?)),
            "--no-scan" => no_scan = true,
            "--export-qos" => {
                default_qos = match args.next().as_deref() {
                    Some("utility") => false,
                    Some("default") => true,
                    _ => return Err(usage.into()),
                }
            }
            "--io-important" => io_important = true,
            "--runs" => runs = args.next().ok_or(usage)?.parse()?,
            _ if file.is_none() && !arg.starts_with("--") => file = Some(PathBuf::from(arg)),
            _ => return Err(usage.into()),
        }
    }
    if scan.is_some() == no_scan {
        return Err(usage.into());
    }
    Ok(Options {
        scan,
        default_qos,
        io_important,
        runs,
        file: file.ok_or(usage)?,
    })
}

fn measure(options: &Options, work: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let indexed = Arc::new(AtomicU64::new(0));
    let finished = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let mut scanner = None;
    if let Some(folder) = &options.scan {
        let config = IndexConfig::new(work.join("catalog.sqlite3"), work.join("cache"));
        println!("scan: {} with {} workers", folder.display(), config.workers);
        let service = IndexService::new(config);
        let folder = folder.clone();
        let (scan_indexed, scan_finished, scan_stop) = (
            Arc::clone(&indexed),
            Arc::clone(&finished),
            Arc::clone(&stop),
        );
        scanner = Some(thread::spawn(move || {
            let mut service = service;
            service.scan(&folder);
            while !scan_stop.load(Ordering::Acquire) {
                match service.next_event(Duration::from_millis(100)) {
                    Some(IndexEvent::Updated { progress, .. }) => {
                        scan_indexed.store(progress.indexed, Ordering::Release);
                    }
                    Some(IndexEvent::Finished {
                        progress, outcome, ..
                    }) => {
                        scan_indexed.store(progress.indexed, Ordering::Release);
                        println!("scan: {outcome:?} after {} files", progress.indexed);
                        scan_finished.store(true, Ordering::Release);
                    }
                    _ => {}
                }
            }
            drop(service);
        }));
        let started = Instant::now();
        while indexed.load(Ordering::Acquire) < 12 {
            if started.elapsed() > Duration::from_secs(300) || finished.load(Ordering::Acquire) {
                return Err("the scan did not start indexing".into());
            }
            thread::sleep(Duration::from_millis(100));
        }
        println!("scan: indexing after {} ms", started.elapsed().as_millis());
    }

    set_thread_class(options.default_qos);
    if options.io_important {
        important_io();
    }
    let edits = RenderRequest::for_settings(&DevelopSettings::default())?.edits;
    let folder = work.join("exported");
    let cores = thread::available_parallelism().map_or(2, NonZeroUsize::get);
    let batch = ExportBatch {
        jobs: vec![ExportJob {
            source: options.file.clone(),
            edits,
            descriptive: None,
            culling: None,
            keywords: None,
            naming: None,
            version: None,
            decoded: None,
        }],
        options: ExportOptions::default(),
        folder,
        template: FilenameTemplate::default(),
        profile: String::new(),
        policy: OverwritePolicy::Overwrite,
        // As the desktop: half the cores, at most four, at utility.
        workers: NonZeroUsize::new((cores / 2).clamp(1, 4)),
        worker_start: Some(utility_class),
    };
    for run in 1..=options.runs {
        let before = indexed.load(Ordering::Acquire);
        thread::sleep(GAP);
        let start = indexed.load(Ordering::Acquire);
        let rate_before = (start - before) as f64 / GAP.as_secs_f64();
        let started = Instant::now();
        let mut line = String::new();
        run_batch(&batch, &AtomicBool::new(false), |progress| {
            if let Some(exported) = &progress.exported {
                line = exported.stage_times();
            } else if let Some(outcome) = &progress.outcome {
                line = format!("{outcome:?}");
            }
        });
        let took = started.elapsed();
        let during = indexed.load(Ordering::Acquire) - start;
        print!("run {run}: total {} ms: {line}", took.as_millis());
        if options.scan.is_some() {
            print!(
                "; scan {during} files during ({:.2}/s), {rate_before:.2}/s before",
                during as f64 / took.as_secs_f64()
            );
            if finished.load(Ordering::Acquire) {
                print!(" (scan had finished)");
            }
        }
        println!();
    }
    stop.store(true, Ordering::Release);
    if let Some(scanner) = scanner {
        let _ = scanner.join();
    }
    Ok(())
}

fn utility_class() {
    #[cfg(target_os = "macos")]
    // SAFETY: sets only the calling thread's own QoS class.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

fn set_thread_class(default: bool) {
    if !default {
        utility_class();
        return;
    }
    #[cfg(target_os = "macos")]
    // SAFETY: sets only the calling thread's own QoS class.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_DEFAULT, 0);
    }
}

fn important_io() {
    #[cfg(target_os = "macos")]
    {
        // <sys/resource.h>: IOPOL_TYPE_DISK, IOPOL_SCOPE_THREAD, IOPOL_IMPORTANT.
        unsafe extern "C" {
            fn setiopolicy_np(iotype: i32, scope: i32, policy: i32) -> i32;
        }
        // SAFETY: changes only the calling thread's I/O policy.
        let status = unsafe { setiopolicy_np(0, 1, 1) };
        assert_eq!(status, 0, "setiopolicy_np");
    }
}
