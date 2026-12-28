//! Measures offline previews (#227, step 3) on a network or external
//! volume: what each policy would cost, then how long the background pass
//! takes to make a 2048 px preview of every photo (All) and how much disk
//! they take.
//!
//! ```sh
//! cargo run --release -p library-index --example offline_previews -- \
//!     /Volumes/photo/2024 [--edited N] [--work DIR]
//! ```
//!
//! `--edited N` gives the first N photos an exposure edit first, so their
//! previews are developed (each reads its whole RAW) rather than the
//! camera's. The catalog, the cache and the durable store go to `--work`
//! (default: a new folder in the temp directory, removed afterwards); the
//! folder itself is only read, and the pass runs at the low priority it
//! runs at in the app.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use catalog_sqlite::{
    EditCatalog, Library, LibraryPhoto, PhotoFilter, PreviewOrigin, PreviewPolicy, PreviewScope,
};
use develop_settings::{ControlId, DevelopSettings, EditDocument, EditHistory, control};
use library_index::{
    IndexConfig, IndexEvent, IndexService, OfflineConfig, OfflinePreviews, OfflineStatus,
    PREVIEW_LONG_EDGE, SystemMounts, VolumeEvent, VolumeMonitor, encode_preview, make_thumbnail,
};
use raw_loader::{InspectOptions, RawDecoder};

const PASS_TIMEOUT: Duration = Duration::from_secs(24 * 3600);

fn main() {
    let mut folder = None;
    let mut work = None;
    let mut edited = 0_usize;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--edited") => {
                edited = args
                    .next()
                    .and_then(|value| value.to_str()?.parse().ok())
                    .unwrap_or_else(|| usage());
            }
            Some("--work") => work = Some(PathBuf::from(args.next().unwrap_or_else(|| usage()))),
            _ if folder.is_none() => folder = Some(PathBuf::from(arg)),
            _ => usage(),
        }
    }
    let folder = std::fs::canonicalize(folder.unwrap_or_else(|| usage())).expect("folder");
    let temporary = work.is_none();
    let work = work.unwrap_or_else(|| {
        std::env::temp_dir().join(format!("lysarkiv-offline-previews-{}", std::process::id()))
    });
    std::fs::create_dir_all(&work).expect("work dir");
    let work = std::fs::canonicalize(&work).expect("work dir");
    assert!(
        !work.starts_with(&folder),
        "the work dir must not be inside the measured folder"
    );
    let catalog = work.join("catalog.sqlite3");
    measure(&folder, &catalog, &work, edited);
    if temporary {
        let _ = std::fs::remove_dir_all(&work);
    }
}

fn usage() -> ! {
    eprintln!("usage: offline_previews <folder> [--edited N] [--work DIR]");
    std::process::exit(2);
}

fn measure(folder: &Path, catalog: &Path, work: &Path, edited: usize) {
    let monitor = VolumeMonitor::start(catalog.to_path_buf(), Arc::new(SystemMounts), None);
    // The monitor reads the mounts once before a scan can find the volume.
    while let Some(event) = monitor.next_event(Duration::from_secs(30)) {
        if matches!(event, VolumeEvent::Volumes { .. }) {
            break;
        }
    }
    let config =
        IndexConfig::new(catalog.to_path_buf(), work.join("cache")).with_volumes(monitor.handle());
    let store = config.thumbnails();
    let mut service = IndexService::new(config);
    let started = Instant::now();
    scan(&mut service, folder);
    let scanned = started.elapsed();
    let photos = photos_in(catalog, folder);
    let Some(first) = photos.first() else {
        eprintln!("no photos in {}", folder.display());
        std::process::exit(1);
    };
    let library = Library::open(catalog).expect("catalog");
    let volume = library
        .volume(first.volume)
        .expect("volume")
        .expect("volume");
    println!(
        "{} photos on {} ({}), scanned with thumbnails in {:.1} s",
        photos.len(),
        volume.display_name(),
        volume.kind.as_str(),
        scanned.as_secs_f64()
    );
    if !volume.kind.offline_capable() {
        eprintln!("the folder is on this Mac: its photos have no offline previews");
        std::process::exit(1);
    }
    let usage = library.preview_usage().expect("usage");
    if let Some(usage) = usage.get(&volume.id) {
        println!(
            "durable thumbnails: {} taking {}",
            usage.durable_thumbnails,
            size(usage.durable_thumbnail_bytes)
        );
    }
    foreground(&photos);
    edit(catalog, &photos[..edited.min(photos.len())]);

    let mut config = OfflineConfig::new(catalog.to_path_buf(), store);
    config.scans = Some(service.scan_gate());
    let previews = OfflinePreviews::start(config).expect("pass");
    settle(&previews);
    println!("\nwhat each policy would cost (before any preview exists; estimated):");
    print_choices(&previews.status(), volume.id);

    let mut library = Library::open(catalog).expect("catalog");
    library
        .set_preview_policy(volume.id, PreviewPolicy::All, None)
        .expect("policy");
    let started = Instant::now();
    settle(&previews);
    let made_in = started.elapsed();
    let status = previews.status();
    let kept = library
        .previews_in(&PreviewScope::Volume(volume.id))
        .expect("previews");
    let mut sizes: Vec<u64> = kept.iter().map(|(_, entry)| entry.byte_size).collect();
    sizes.sort_unstable();
    let developed = kept
        .iter()
        .filter(|(_, entry)| entry.origin == PreviewOrigin::Developed)
        .count();
    let total: u64 = sizes.iter().sum();
    let count = sizes.len().max(1) as u64;
    println!(
        "\nAll: {} previews ({} developed) in {:.1} s, {:.0} ms each at low priority",
        kept.len(),
        developed,
        made_in.as_secs_f64(),
        made_in.as_secs_f64() * 1000.0 / count as f64
    );
    println!(
        "  disk: {} in all; mean {}, median {}, largest {}",
        size(total),
        size(total / count),
        size(sizes.get(sizes.len() / 2).copied().unwrap_or(0)),
        size(sizes.last().copied().unwrap_or(0))
    );
    for origin in [PreviewOrigin::Embedded, PreviewOrigin::Developed] {
        let of: Vec<u64> = kept
            .iter()
            .filter(|(_, entry)| entry.origin == origin)
            .map(|(_, entry)| entry.byte_size)
            .collect();
        if !of.is_empty() {
            println!(
                "  {}: {} previews, mean {}",
                format!("{origin:?}").to_lowercase(),
                of.len(),
                size(of.iter().sum::<u64>() / of.len() as u64)
            );
        }
    }
    println!(
        "  per 1,000 photos: {} and {:.1} min",
        size(total * 1000 / count),
        made_in.as_secs_f64() * 1000.0 / count as f64 / 60.0
    );
    println!("\nwhat each policy would cost now (measured mean):");
    print_choices(&status, volume.id);

    library
        .set_preview_policy(volume.id, PreviewPolicy::Selected, None)
        .expect("policy");
    let started = Instant::now();
    settle(&previews);
    let kept_after = library
        .previews_in(&PreviewScope::Volume(volume.id))
        .expect("previews")
        .len();
    println!(
        "\nback to Selected: planned in {:.0} ms; {kept_after} previews kept as viewed ones \
         (within the budget)",
        started.elapsed().as_secs_f64() * 1000.0
    );
    drop(previews);
    drop(service);
    drop(monitor);
}

/// One embedded preview's read, decode, resize and encode, in the
/// foreground at normal priority (the pass runs at utility priority, which
/// is slower on a busy Mac).
fn foreground(photos: &[LibraryPhoto]) {
    let mut read = Duration::ZERO;
    let mut made = Duration::ZERO;
    let mut count = 0_u32;
    for photo in photos.iter().take(10) {
        let started = Instant::now();
        let Ok(inspection) = RawDecoder.inspect(
            &photo.path,
            InspectOptions {
                embedded_preview: true,
            },
        ) else {
            continue;
        };
        let Some(preview) = inspection.preview else {
            continue;
        };
        read += started.elapsed();
        let started = Instant::now();
        let image = make_thumbnail(preview, inspection.capture.orientation, PREVIEW_LONG_EDGE)
            .expect("resize");
        encode_preview(&image).expect("encode");
        made += started.elapsed();
        count += 1;
    }
    if count > 0 {
        println!(
            "one embedded preview in the foreground: {:.0} ms to read and decode, {:.0} ms to \
             resize and encode",
            read.as_secs_f64() * 1000.0 / f64::from(count),
            made.as_secs_f64() * 1000.0 / f64::from(count)
        );
    }
}

fn scan(service: &mut IndexService, folder: &Path) {
    let generation = service.scan(folder);
    loop {
        let Some(event) = service.next_event(PASS_TIMEOUT) else {
            eprintln!("the scan timed out");
            std::process::exit(1);
        };
        if event.generation() != Some(generation) {
            continue;
        }
        if let IndexEvent::Finished {
            outcome, message, ..
        } = event
        {
            println!(
                "scan: {outcome:?}{}",
                message.map(|m| format!(" ({m})")).unwrap_or_default()
            );
            return;
        }
    }
}

fn photos_in(catalog: &Path, folder: &Path) -> Vec<LibraryPhoto> {
    let library = Library::open(catalog).expect("catalog");
    let Some(root) = library.find_root(folder).expect("root") else {
        return Vec::new();
    };
    let mut photos = library
        .photos_in_root(root.id, &PhotoFilter::default())
        .expect("photos");
    photos.sort_by(|a, b| a.path.cmp(&b.path));
    photos
}

/// Exposure +0.5 on each of `photos`, so its preview is developed.
fn edit(catalog: &Path, photos: &[LibraryPhoto]) {
    if photos.is_empty() {
        return;
    }
    let mut edits = EditCatalog::open(catalog).expect("edits");
    let spec = control(ControlId::EXPOSURE.as_str()).expect("exposure");
    for photo in photos {
        let mut document = EditDocument::new(DevelopSettings::default(), EditHistory::new(50));
        document.preview(spec, 0.5).expect("preview");
        document.commit_control(spec);
        edits.save(&photo.id, &document).expect("save");
    }
    println!("edited {} photos (exposure +0.5)", photos.len());
}

fn settle(previews: &OfflinePreviews) {
    previews.poke();
    if !previews.wait_settled(PASS_TIMEOUT) {
        eprintln!("the pass did not settle");
        std::process::exit(1);
    }
}

fn print_choices(status: &OfflineStatus, volume: catalog_sqlite::VolumeId) {
    let Some(volume) = status.volume(volume) else {
        return;
    };
    println!(
        "  {:<10} {:>8} {:>8} {:>10} {:>10} {:>10} {:>12} {:>12}",
        "policy", "pinned", "missing", "developed", "disk", "more disk", "read", "at 100 MB/s"
    );
    for cost in &volume.choices {
        println!(
            "  {:<10} {:>8} {:>8} {:>10} {:>10} {:>10} {:>12} {:>12}",
            cost.policy.label(),
            cost.pinned,
            cost.missing,
            cost.missing_developed,
            size(cost.disk_bytes),
            size(cost.more_disk_bytes),
            size(cost.read_bytes),
            duration(cost.read_bytes as f64 / 100e6)
        );
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1_000_000 => format!("{:.0} kB", bytes as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.2} GB", bytes as f64 / 1e9),
    }
}

fn duration(seconds: f64) -> String {
    if seconds < 90.0 {
        format!("{seconds:.0} s")
    } else if seconds < 5400.0 {
        format!("{:.0} min", seconds / 60.0)
    } else {
        format!("{:.1} h", seconds / 3600.0)
    }
}
