//! Quitting during the offline pass's thumbnail moves (#234). In a test
//! binary of its own: closing the process's write gate is for good.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use catalog_sqlite::{
    Library, PhotoFilter, ScanOutcome, Storage, ThumbnailKeeping, VolumeIdentity,
};
use library_index::{
    IndexConfig, IndexEvent, IndexService, MonitorOptions, Mount, MountSource, OfflineConfig,
    OfflinePreviews, Reach, ThumbnailStore, VolumeMonitor, identity_from_mount, probe_directory,
};
use render_core::writes::WRITES;

const FIXTURES: [&str; 3] = [
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "pentax-k10d-iso100.pef",
];
const COPIES: usize = 12;

#[derive(Default)]
struct FakeMounts {
    table: Mutex<Vec<Mount>>,
}

impl MountSource for FakeMounts {
    fn mounts(&self) -> io::Result<Vec<Mount>> {
        Ok(self.table.lock().unwrap().clone())
    }

    fn identify(&self, mount: &Mount) -> VolumeIdentity {
        identity_from_mount(mount)
    }

    fn probe(&self, path: &Path) -> Reach {
        probe_directory(path)
    }
}

fn count_files(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                count_files(&path)
            } else {
                usize::from(path.extension().is_some_and(|ext| ext == "jpg"))
            }
        })
        .sum()
}

/// Each thumbnail row names the storage that holds its file: what a
/// process that exits now leaves.
fn rows_match_files(catalog: &Path, store: &ThumbnailStore, root: &Path) -> (usize, usize) {
    let library = Library::open(catalog).unwrap();
    let root = library.find_root(root).unwrap().expect("root");
    let photos = library
        .photos_in_root(root.id, &PhotoFilter::default())
        .unwrap();
    assert_eq!(photos.len(), FIXTURES.len() * COPIES);
    let mut in_cache = 0;
    for photo in &photos {
        let entry = photo.thumbnail.as_ref().expect("thumbnail");
        let path = store.path_in(entry.storage, &entry.cache_key);
        assert!(
            path.is_file(),
            "{}'s row says {:?}, but its file is not there",
            photo.file_name,
            entry.storage
        );
        in_cache += usize::from(entry.storage == Storage::Cache);
    }
    (in_cache, photos.len() - in_cache)
}

#[test]
fn quitting_during_thumbnail_moves_leaves_every_row_naming_its_file() {
    require_raw_fixtures!(FIXTURES);
    let base =
        std::env::temp_dir().join(format!("lysarkiv234-offline-quit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let base = fs::canonicalize(&base).unwrap();
    let share = base.join("Volumes/photo");
    let folder = share.join("2024");
    fs::create_dir_all(&folder).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    for copy in 0..COPIES {
        for name in FIXTURES {
            let target = folder.join(format!("{copy:02}-{name}"));
            let mut bytes = fs::read(fixtures.join(name)).unwrap();
            // A distinct file version, so a thumbnail of its own.
            bytes.push(copy as u8);
            fs::write(target, bytes).unwrap();
        }
    }
    let mounts = Arc::new(FakeMounts::default());
    mounts.table.lock().unwrap().push(Mount {
        path: share.clone(),
        source: "//user@NAS/photo".to_owned(),
        fs_type: "smbfs".to_owned(),
        read_only: false,
        local: false,
        hidden: false,
        fsid: 0,
    });
    let catalog: PathBuf = base.join("catalog.sqlite3");
    let source: Arc<dyn MountSource> = mounts.clone();
    let monitor = VolumeMonitor::start_with(
        catalog.clone(),
        source,
        None,
        MonitorOptions {
            poll: Duration::from_secs(3600),
            probe_deadline: Duration::from_millis(1500),
        },
    );
    let mut config =
        IndexConfig::new(catalog.clone(), base.join("cache")).with_volumes(monitor.handle());
    config.workers = 2;
    let store = config.thumbnails();
    let mut service = IndexService::new(config);
    let generation = service.scan(&folder);
    loop {
        let event = service
            .next_event(Duration::from_secs(300))
            .expect("scan event");
        if event.generation() != Some(generation) {
            continue;
        }
        if let IndexEvent::Finished { outcome, .. } = event {
            assert_eq!(outcome, ScanOutcome::Completed);
            break;
        }
    }
    // A share's thumbnails are durable; keeping them in the cache instead
    // makes the pass move every one.
    assert_eq!(
        rows_match_files(&catalog, &store, &folder),
        (0, FIXTURES.len() * COPIES)
    );
    Library::open(&catalog)
        .unwrap()
        .set_thumbnail_keeping(ThumbnailKeeping::Cache)
        .unwrap();
    let cache = store.thumbnail_root(Storage::Cache);
    let previews = OfflinePreviews::start(OfflineConfig::new(catalog.clone(), store.clone()))
        .expect("offline previews");
    previews.poke();
    // Quit as soon as the first file has moved: the app's order, the
    // threads told to stop, then the write gate closed.
    let deadline = Instant::now() + Duration::from_secs(120);
    while count_files(&cache) == 0 {
        assert!(Instant::now() < deadline, "the pass never moved a file");
        std::thread::yield_now();
    }
    let threads = previews.stop_threads();
    assert_eq!(WRITES.close(Duration::from_secs(10)), 0);
    // What the process would leave if it exited here.
    let (moved, left) = rows_match_files(&catalog, &store, &folder);
    eprintln!("quit after {moved} moves recorded, {left} left to move");
    assert!(moved >= 1, "the batch under way was recorded");

    // A pass after the gate closed moves nothing.
    for thread in threads {
        thread.join().unwrap();
    }
    drop(previews);
    let files = (
        count_files(&cache),
        count_files(&store.thumbnail_root(Storage::Durable)),
    );
    let again = OfflinePreviews::start(OfflineConfig::new(catalog.clone(), store.clone()))
        .expect("offline previews");
    again.poke();
    // It stops at its first move, refused; the first pass moved within
    // moments of starting.
    std::thread::sleep(Duration::from_secs(2));
    drop(again);
    assert_eq!(rows_match_files(&catalog, &store, &folder), (moved, left));
    assert_eq!(
        (
            count_files(&cache),
            count_files(&store.thumbnail_root(Storage::Durable))
        ),
        files
    );
    drop(service);
    drop(monitor);
    let _ = fs::remove_dir_all(&base);
}
