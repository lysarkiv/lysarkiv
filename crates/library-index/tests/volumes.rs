//! Volumes coming and going (#227), with a fake mount table over temporary
//! folders standing in for a NAS share.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use catalog_sqlite::{
    Availability, Library, LibraryPhoto, PhotoFilter, PhotoId, ScanOutcome, VolumeId,
    VolumeIdentity, VolumeKind, VolumeState,
};
use library_index::{
    IndexConfig, IndexEvent, IndexService, MonitorOptions, Mount, MountSource, Reach,
    RefreshReason, ScanProgress, VolumeEvent, VolumeMonitor, VolumeQuestion, identity_from_mount,
    probe_directory,
};

const FIXTURES: [&str; 3] = [
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "pentax-k10d-iso100.pef",
];

#[derive(Default)]
struct FakeMounts {
    table: Mutex<Vec<Mount>>,
    uuids: Mutex<HashMap<PathBuf, String>>,
    /// Makes every probe hang, like a share whose server has gone.
    hang: AtomicBool,
    /// Mounts whose identify and probe block until taken out, like a drive
    /// stuck in the kernel (#308).
    stuck: Mutex<HashSet<PathBuf>>,
    /// Identify and probe calls made on a stuck mount, and how many of
    /// them were running at once at most.
    blocked: Mutex<HashMap<PathBuf, usize>>,
    running: AtomicUsize,
    peak: AtomicUsize,
}

impl FakeMounts {
    fn mount(&self, path: &Path, source: &str, fs_type: &str) {
        // Each mounting gets its own file-system ID, as on the system.
        static FSID: AtomicU64 = AtomicU64::new(1);
        self.table.lock().unwrap().push(Mount {
            path: path.to_path_buf(),
            source: source.to_owned(),
            fs_type: fs_type.to_owned(),
            read_only: false,
            local: fs_type != "smbfs",
            hidden: false,
            fsid: FSID.fetch_add(1, Ordering::Relaxed),
        });
    }

    /// Blocks while `path` is stuck.
    fn block(&self, path: &Path) {
        if !self.stuck.lock().unwrap().contains(path) {
            return;
        }
        *self
            .blocked
            .lock()
            .unwrap()
            .entry(path.to_path_buf())
            .or_default() += 1;
        let running = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(running, Ordering::SeqCst);
        while self.stuck.lock().unwrap().contains(path) {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.running.fetch_sub(1, Ordering::SeqCst);
    }

    fn blocked_calls(&self, path: &Path) -> usize {
        self.blocked.lock().unwrap().get(path).copied().unwrap_or(0)
    }

    fn unmount(&self, path: &Path) {
        self.table
            .lock()
            .unwrap()
            .retain(|mount| mount.path != path);
    }
}

impl MountSource for FakeMounts {
    fn mounts(&self) -> io::Result<Vec<Mount>> {
        Ok(self.table.lock().unwrap().clone())
    }

    fn describe(&self, mount: &Mount) -> VolumeIdentity {
        let mut identity = identity_from_mount(mount);
        identity.volume_uuid = self.uuids.lock().unwrap().get(&mount.path).cloned();
        identity
    }

    fn identify(&self, mount: &Mount) -> VolumeIdentity {
        self.block(&mount.path);
        self.describe(mount)
    }

    fn probe(&self, path: &Path) -> Reach {
        self.block(path);
        while self.hang.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(20));
        }
        probe_directory(path)
    }
}

/// A photo row's id, availability, seen scan, missing time and path.
type StoredRow = (String, String, Option<i64>, Option<i64>, String);

struct Setup {
    base: PathBuf,
    mounts: Arc<FakeMounts>,
    monitor: VolumeMonitor,
    service: IndexService,
}

impl Setup {
    /// A share `smb://nas/photo` at `<base>/Volumes/photo`, with the
    /// fixtures in `2024`, scanned once.
    fn new(name: &str) -> (Self, Vec<LibraryPhoto>) {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let base = std::env::temp_dir().join(format!(
            "lysarkiv227-volumes-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let base = fs::canonicalize(&base).unwrap();
        let share = base.join("Volumes/photo");
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
        fs::create_dir_all(share.join("2024")).unwrap();
        for name in FIXTURES {
            fs::copy(fixtures.join(name), share.join("2024").join(name)).unwrap();
        }
        let mounts = Arc::new(FakeMounts::default());
        mounts.mount(&share, "//tk@NAS/photo", "smbfs");
        let catalog = base.join("catalog.sqlite3");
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
            IndexConfig::new(catalog, base.join("cache")).with_volumes(monitor.handle());
        config.workers = 2;
        let mut setup = Self {
            base,
            mounts,
            monitor,
            service: IndexService::new(config),
        };
        let first = setup.scan(&share.join("2024"));
        assert_eq!(first.outcome, ScanOutcome::Completed, "{:?}", first.message);
        let photos = setup.photos(&share.join("2024"));
        assert_eq!(photos.len(), FIXTURES.len());
        assert!(photos.iter().all(|photo| photo.fingerprint.is_some()));
        (setup, photos)
    }

    fn library(&self) -> Library {
        Library::open(&self.base.join("catalog.sqlite3")).unwrap()
    }

    fn photos(&self, root: &Path) -> Vec<LibraryPhoto> {
        let library = self.library();
        let root = library.find_root(root).unwrap().expect("root");
        library
            .photos_in_root(root.id, &PhotoFilter::default())
            .unwrap()
    }

    fn scan(&mut self, root: &Path) -> Scan {
        let generation = self.service.scan(root);
        let mut scan = Scan {
            outcome: ScanOutcome::Failed,
            message: None,
            progress: ScanProgress::default(),
            photos: HashMap::new(),
        };
        loop {
            let event = self
                .service
                .next_event(Duration::from_secs(120))
                .expect("scan event");
            assert_eq!(event.generation(), Some(generation));
            match event {
                IndexEvent::Snapshot { photos, .. } | IndexEvent::Updated { photos, .. } => {
                    for photo in photos {
                        scan.photos.insert(photo.id.clone(), photo);
                    }
                }
                IndexEvent::Finished {
                    outcome,
                    progress,
                    message,
                    ..
                } => {
                    scan.outcome = outcome;
                    scan.progress = progress;
                    scan.message = message;
                    return scan;
                }
                IndexEvent::Background { .. }
                | IndexEvent::Added { .. }
                | IndexEvent::SyncIdle { .. }
                | IndexEvent::Import { .. } => {}
            }
        }
    }

    /// Waits for the first monitor event `pick` accepts.
    fn wait<T>(&self, mut pick: impl FnMut(VolumeEvent) -> Option<T>) -> T {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let event = self.monitor.next_event(remaining).expect("monitor event");
            if let Some(found) = pick(event) {
                return found;
            }
        }
    }

    fn wait_online(&self, volume: VolumeId) {
        self.wait(|event| match event {
            VolumeEvent::Volumes { came_online, .. } if came_online.contains(&volume) => Some(()),
            _ => None,
        });
    }

    fn wait_offline(&self, volume: VolumeId) {
        self.wait(|event| match event {
            VolumeEvent::Volumes { went_offline, .. } if went_offline.contains(&volume) => Some(()),
            _ => None,
        });
    }

    fn question(&self) -> VolumeQuestion {
        self.wait(|event| match event {
            VolumeEvent::Question(question) => Some(question),
            _ => None,
        })
    }

    /// Whether the monitor asks anything within a short while.
    fn asks_again(&self) -> bool {
        while let Some(event) = self.monitor.next_event(Duration::from_millis(500)) {
            if matches!(event, VolumeEvent::Question(_)) {
                return true;
            }
        }
        false
    }

    /// Unmounts the share and moves its folder out of the way.
    fn unplug(&self, mount: &Path, volume: VolumeId) -> PathBuf {
        let away = self.base.join("away");
        fs::rename(mount, &away).unwrap();
        self.mounts.unmount(mount);
        self.monitor.refresh(RefreshReason::Unmounted);
        self.wait_offline(volume);
        away
    }

    /// The rows as stored: what a volume going away must not change.
    fn stored_rows(&self) -> Vec<StoredRow> {
        let connection = rusqlite::Connection::open(self.base.join("catalog.sqlite3")).unwrap();
        let mut statement = connection
            .prepare(
                "SELECT id, availability, seen_scan, missing_unix_ms, source_path
                 FROM photos ORDER BY id",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

struct Scan {
    outcome: ScanOutcome,
    message: Option<String>,
    progress: ScanProgress,
    photos: HashMap<PhotoId, LibraryPhoto>,
}

#[test]
fn unplugging_writes_nothing_and_a_remount_elsewhere_just_works() {
    require_raw_fixtures!(FIXTURES);
    let (mut setup, photos) = Setup::new("unplug");
    let share = setup.base.join("Volumes/photo");
    let volume_id = photos[0].volume;
    let volume = setup.library().volume(volume_id).unwrap().unwrap();
    assert_eq!(volume.kind, VolumeKind::Network);
    assert_eq!(volume.share_url.as_deref(), Some("smb://nas/photo"));
    assert_eq!(volume.display_name(), "photo on nas");
    assert_eq!(volume.state, VolumeState::Online);

    // Unplugged: the volume goes offline and its photos show offline, but
    // no photo row is written, not even by a scan of its folder.
    let away = setup.unplug(&share, volume_id);
    let before = setup.stored_rows();
    let offline = setup.photos(&share.join("2024"));
    assert!(
        offline
            .iter()
            .all(|photo| photo.availability == Availability::Offline)
    );
    let scan = setup.scan(&share.join("2024"));
    assert_eq!(scan.outcome, ScanOutcome::VolumeOffline);
    assert_eq!(
        scan.message.as_deref(),
        Some("photo on nas is not connected")
    );
    assert_eq!(scan.progress.queued, 0);
    assert!(
        scan.photos
            .values()
            .all(|photo| photo.availability == Availability::Offline)
    );
    assert_eq!(setup.stored_rows(), before);

    // Remounted as `photo-1`: the same volume, its paths follow, the same
    // ids come back online without re-reading anything.
    let elsewhere = setup.base.join("Volumes/photo-1");
    fs::rename(&away, &elsewhere).unwrap();
    setup
        .mounts
        .mount(&elsewhere, "//someone@nas:445/Photo", "smbfs");
    setup.monitor.refresh(RefreshReason::Mounted);
    setup.wait_online(volume_id);
    let library = setup.library();
    assert_eq!(
        library.volume(volume_id).unwrap().unwrap().mount_path,
        elsewhere
    );
    assert!(library.find_root(&share.join("2024")).unwrap().is_none());
    drop(library);
    let back = setup.scan(&elsewhere.join("2024"));
    assert_eq!(back.outcome, ScanOutcome::Completed, "{:?}", back.message);
    assert_eq!(back.progress.queued, 0, "nothing is re-read");
    let remounted = setup.photos(&elsewhere.join("2024"));
    assert_eq!(
        remounted.iter().map(|photo| &photo.id).collect::<Vec<_>>(),
        photos.iter().map(|photo| &photo.id).collect::<Vec<_>>()
    );
    for photo in &remounted {
        assert_eq!(photo.availability, Availability::Online);
        assert!(photo.path.starts_with(&elsewhere));
    }

    // A trashed photo is missing, not offline.
    fs::remove_file(&remounted[0].path).unwrap();
    let trashed = setup.scan(&elsewhere.join("2024"));
    assert_eq!(trashed.outcome, ScanOutcome::Completed);
    assert_eq!(
        trashed.photos[&remounted[0].id].availability,
        Availability::Missing
    );
    let counts = setup.library().volume_counts().unwrap()[&volume_id];
    assert_eq!((counts.photos, counts.missing), (3, 1));

    // Unplugged again, the missing photo shows offline like the rest, and
    // still knows it was missing.
    setup.unplug(&elsewhere, volume_id);
    let offline = setup.photos(&elsewhere.join("2024"));
    assert!(
        offline
            .iter()
            .all(|photo| photo.availability == Availability::Offline)
    );
    assert!(
        offline
            .iter()
            .any(|photo| photo.id == remounted[0].id && photo.missing_when_scanned)
    );
}

#[test]
fn a_share_under_another_host_name_is_asked_about_once() {
    require_raw_fixtures!(FIXTURES);
    let (mut setup, photos) = Setup::new("host");
    let share = setup.base.join("Volumes/photo");
    let volume_id = photos[0].volume;
    let away = setup.unplug(&share, volume_id);

    // The same share by its address: the content matches, so the monitor
    // asks, and leaves the volume offline until answered.
    setup
        .mounts
        .mount(&share, "//tk@192.168.1.20/photo", "smbfs");
    fs::rename(&away, &share).unwrap();
    setup.monitor.refresh(RefreshReason::Mounted);
    let question = setup.question();
    assert_eq!(question.volume, volume_id);
    assert_eq!(question.known, "photo on nas");
    assert_eq!(question.found, "photo on 192.168.1.20");
    assert_eq!(question.identity, "smb://192.168.1.20/photo");
    assert_eq!(
        (question.sampled, question.matched, question.photos),
        (3, 3, 3)
    );
    setup.monitor.refresh(RefreshReason::Poll);
    assert!(!setup.asks_again(), "asked once");
    let undecided = setup.scan(&share.join("2024"));
    assert_eq!(undecided.outcome, ScanOutcome::VolumeOffline);
    assert!(
        undecided
            .message
            .as_deref()
            .is_some_and(|message| message.starts_with("first answer whether")),
        "{:?}",
        undecided.message
    );
    assert_eq!(
        setup.library().volume(volume_id).unwrap().unwrap().state,
        VolumeState::Offline
    );

    // Yes: the address becomes an alias, and the volume comes online.
    setup.monitor.identify(volume_id, true);
    setup.wait_online(volume_id);
    let volume = setup.library().volume(volume_id).unwrap().unwrap();
    assert_eq!(volume.aliases, vec!["smb://192.168.1.20/photo".to_owned()]);
    assert_eq!(volume.share_url.as_deref(), Some("smb://nas/photo"));
    let scan = setup.scan(&share.join("2024"));
    assert_eq!(scan.outcome, ScanOutcome::Completed, "{:?}", scan.message);
    assert_eq!(scan.photos.len(), photos.len(), "no duplicates");

    // Remembered: the next mount by that address is simply the volume.
    let away = setup.unplug(&share, volume_id);
    fs::rename(&away, &share).unwrap();
    setup
        .mounts
        .mount(&share, "//tk@192.168.1.20/photo", "smbfs");
    setup.monitor.refresh(RefreshReason::Mounted);
    setup.wait_online(volume_id);
}

#[test]
fn keeping_a_look_alike_separate_is_remembered() {
    require_raw_fixtures!(FIXTURES);
    let (setup, photos) = Setup::new("separate");
    let share = setup.base.join("Volumes/photo");
    let volume_id = photos[0].volume;
    let away = setup.unplug(&share, volume_id);
    fs::rename(&away, &share).unwrap();
    setup.mounts.mount(&share, "//tk@backup/photo", "smbfs");
    setup.monitor.refresh(RefreshReason::Mounted);
    let question = setup.question();
    setup.monitor.identify(question.volume, false);
    setup.wait(|event| matches!(event, VolumeEvent::QuestionClosed(_)).then_some(()));
    let volume = setup.library().volume(volume_id).unwrap().unwrap();
    assert_eq!(volume.refused, vec!["smb://backup/photo".to_owned()]);
    assert_eq!(volume.state, VolumeState::Offline);
    setup.monitor.refresh(RefreshReason::Wake);
    assert!(!setup.asks_again());
}

#[test]
fn a_different_disk_at_a_known_path_is_not_taken_for_the_share() {
    require_raw_fixtures!(FIXTURES);
    let (mut setup, photos) = Setup::new("other-disk");
    let share = setup.base.join("Volumes/photo");
    let volume_id = photos[0].volume;
    let away = setup.unplug(&share, volume_id);

    // A disk named "photo" with other content takes the share's path.
    fs::create_dir_all(share.join("2024")).unwrap();
    fs::write(share.join("2024/notes.txt"), b"not the share").unwrap();
    setup.mounts.uuids.lock().unwrap().insert(
        share.clone(),
        "0D7C1D8E-1111-2222-3333-444455556666".to_owned(),
    );
    setup.mounts.mount(&share, "/dev/disk9s1", "apfs");
    setup.monitor.refresh(RefreshReason::Mounted);
    assert!(!setup.asks_again(), "nothing in common: not asked");
    assert_eq!(
        setup.library().volume(volume_id).unwrap().unwrap().state,
        VolumeState::Offline
    );

    // Scanning the folder there files it under the disk; the share's
    // photos stay offline, none missing.
    let scan = setup.scan(&share.join("2024"));
    assert_eq!(scan.outcome, ScanOutcome::Completed, "{:?}", scan.message);
    assert!(scan.photos.is_empty());
    let library = setup.library();
    let disk = library
        .volumes()
        .unwrap()
        .into_iter()
        .find(|volume| volume.volume_uuid.is_some())
        .expect("the disk is a volume");
    assert_ne!(disk.id, volume_id);
    assert_eq!(disk.kind, VolumeKind::External);
    assert_eq!(disk.state, VolumeState::Online);
    let root = library
        .recent_roots(10)
        .unwrap()
        .into_iter()
        .find(|root| root.volume == volume_id)
        .unwrap();
    let share_photos = library
        .photos_in_root(root.id, &PhotoFilter::default())
        .unwrap();
    assert_eq!(share_photos.len(), photos.len());
    assert!(
        share_photos
            .iter()
            .all(|photo| photo.availability == Availability::Offline && !photo.missing_when_scanned)
    );
    drop(library);
    fs::remove_dir_all(&share).unwrap();
    setup.mounts.unmount(&share);
    fs::rename(&away, &share).unwrap();
}

#[test]
fn an_unreadable_subfolder_does_not_make_its_photos_missing() {
    require_raw_fixtures!(FIXTURES);
    use std::os::unix::fs::PermissionsExt;

    let (mut setup, _) = Setup::new("unreadable");
    let share = setup.base.join("Volumes/photo");
    let sub = share.join("2024/sub");
    fs::create_dir_all(&sub).unwrap();
    fs::rename(share.join("2024").join(FIXTURES[2]), sub.join(FIXTURES[2])).unwrap();
    let first = setup.scan(&share.join("2024"));
    assert_eq!(first.outcome, ScanOutcome::Completed);
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o000)).unwrap();
    let listed = fs::read_dir(&sub).is_ok();
    let partial = setup.scan(&share.join("2024"));
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
    if listed {
        // Running as root: permissions do not apply.
        return;
    }
    assert_eq!(
        partial.outcome,
        ScanOutcome::Partial,
        "{:?}",
        partial.message
    );
    let hidden: Vec<&LibraryPhoto> = partial
        .photos
        .values()
        .filter(|photo| photo.path.starts_with(&sub))
        .collect();
    assert_eq!(hidden.len(), 1);
    assert_eq!(hidden[0].availability, Availability::Online);
}

#[test]
fn a_share_that_stops_answering_is_unresponsive_within_the_deadline() {
    require_raw_fixtures!(FIXTURES);
    let (mut setup, photos) = Setup::new("dead");
    let share = setup.base.join("Volumes/photo");
    let volume_id = photos[0].volume;
    setup.mounts.hang.store(true, Ordering::Release);
    let started = std::time::Instant::now();
    setup.monitor.refresh(RefreshReason::Wake);
    setup.wait_offline(volume_id);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        setup.library().volume(volume_id).unwrap().unwrap().state,
        VolumeState::Unresponsive
    );
    let before = setup.stored_rows();
    let scan = setup.scan(&share.join("2024"));
    assert_eq!(scan.outcome, ScanOutcome::VolumeOffline);
    assert_eq!(
        scan.message.as_deref(),
        Some("photo on nas is not responding")
    );
    assert!(
        scan.photos
            .values()
            .all(|photo| photo.availability == Availability::Offline)
    );
    assert_eq!(setup.stored_rows(), before);

    // The server answers again: the retry brings the volume back.
    setup.mounts.hang.store(false, Ordering::Release);
    setup.wait_online(volume_id);
}

#[test]
fn a_mount_with_no_catalogued_folders_is_never_identified_or_probed() {
    require_raw_fixtures!(FIXTURES);
    let (mut setup, photos) = Setup::new("unrelated");
    let volume_id = photos[0].volume;
    // A disk the catalog has never seen, whose drive would hang anyone
    // who asked it anything.
    let other = setup.base.join("Volumes/Backup");
    fs::create_dir_all(&other).unwrap();
    setup.mounts.stuck.lock().unwrap().insert(other.clone());
    setup.mounts.mount(&other, "/dev/disk7s1", "apfs");
    for reason in [
        RefreshReason::Mounted,
        RefreshReason::Wake,
        RefreshReason::Active,
        RefreshReason::Retry,
        RefreshReason::Poll,
        RefreshReason::Scan,
    ] {
        setup.monitor.refresh(reason);
    }
    // The share's folder still scans, through the monitor.
    let scan = setup.scan(&setup.base.join("Volumes/photo/2024"));
    assert_eq!(scan.outcome, ScanOutcome::Completed, "{:?}", scan.message);
    setup.monitor.rename(volume_id, Some("Archive".to_owned()));
    setup.wait(|event| match event {
        VolumeEvent::Volumes { volumes, .. }
            if volumes
                .iter()
                .any(|status| status.volume.label.as_deref() == Some("Archive")) =>
        {
            Some(())
        }
        _ => None,
    });
    assert_eq!(setup.mounts.blocked_calls(&other), 0, "never asked");
    let library = setup.library();
    assert!(
        library
            .volumes()
            .unwrap()
            .iter()
            .all(|volume| volume.mount_path != other),
        "not catalogued either"
    );
    assert_eq!(
        library.volume(volume_id).unwrap().unwrap().state,
        VolumeState::Online
    );
    setup.mounts.stuck.lock().unwrap().clear();
}

#[test]
fn a_stuck_catalogued_volume_holds_one_thread_and_the_library_stays_usable() {
    require_raw_fixtures!(FIXTURES);
    let (mut setup, photos) = Setup::new("stuck");
    let share = setup.base.join("Volumes/photo");
    let volume_id = photos[0].volume;
    setup.mounts.stuck.lock().unwrap().insert(share.clone());
    setup.monitor.refresh(RefreshReason::Wake);
    setup.wait_offline(volume_id);
    assert_eq!(
        setup.library().volume(volume_id).unwrap().unwrap().state,
        VolumeState::Unresponsive
    );

    // Asked again and again: no second call is started on it.
    for _ in 0..10 {
        setup.monitor.refresh(RefreshReason::Wake);
        setup.monitor.refresh(RefreshReason::Retry);
        setup.monitor.refresh(RefreshReason::Mounted);
    }
    let scan = setup.scan(&share.join("2024"));
    assert_eq!(scan.outcome, ScanOutcome::VolumeOffline);
    assert_eq!(
        scan.message.as_deref(),
        Some("photo on nas is not responding")
    );
    assert_eq!(setup.mounts.blocked_calls(&share), 1);
    assert_eq!(setup.mounts.peak.load(Ordering::SeqCst), 1);
    assert_eq!(
        setup.library().volume(volume_id).unwrap().unwrap().state,
        VolumeState::Unresponsive
    );

    // The rest of the Library goes on: a folder elsewhere scans, and the
    // monitor answers.
    let local = setup.base.join("local");
    fs::create_dir_all(&local).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    fs::copy(fixtures.join(FIXTURES[0]), local.join(FIXTURES[0])).unwrap();
    let elsewhere = setup.scan(&local);
    assert_eq!(
        elsewhere.outcome,
        ScanOutcome::Completed,
        "{:?}",
        elsewhere.message
    );
    assert_eq!(elsewhere.photos.len(), 1);
    setup.monitor.rename(volume_id, Some("Stuck".to_owned()));
    setup.wait(|event| match event {
        VolumeEvent::Volumes { volumes, .. }
            if volumes
                .iter()
                .any(|status| status.volume.label.as_deref() == Some("Stuck")) =>
        {
            Some(())
        }
        _ => None,
    });

    // Stopping the monitor does not wait for the stuck call.
    let stopping = Instant::now();
    for thread in setup.monitor.stop_threads() {
        thread.join().unwrap();
    }
    assert!(
        stopping.elapsed() < Duration::from_secs(2),
        "{:?}",
        stopping.elapsed()
    );
    assert_eq!(setup.mounts.running.load(Ordering::SeqCst), 1);
    setup.mounts.stuck.lock().unwrap().clear();
}

#[test]
fn a_disk_stuck_in_io_elsewhere_is_still_recognised_and_not_duplicated() {
    require_raw_fixtures!(FIXTURES);
    let (mut setup, _) = Setup::new("described");
    let disk = setup.base.join("Volumes/WD");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    fs::create_dir_all(disk.join("2023")).unwrap();
    fs::copy(
        fixtures.join(FIXTURES[0]),
        disk.join("2023").join(FIXTURES[0]),
    )
    .unwrap();
    setup.mounts.uuids.lock().unwrap().insert(
        disk.clone(),
        "5EED0000-1111-2222-3333-444455556666".to_owned(),
    );
    setup.mounts.mount(&disk, "/dev/disk7s1", "apfs");
    setup.monitor.refresh(RefreshReason::Mounted);
    let first = setup.scan(&disk.join("2023"));
    assert_eq!(first.outcome, ScanOutcome::Completed, "{:?}", first.message);
    let volume_id = setup.photos(&disk.join("2023"))[0].volume;
    let volumes_before = setup.library().volumes().unwrap().len();

    // Unplugged and plugged in again: a new mounting, not yet described.
    setup.mounts.unmount(&disk);
    setup.monitor.refresh(RefreshReason::Unmounted);
    setup.wait_offline(volume_id);
    setup.mounts.mount(&disk, "/dev/disk7s1", "apfs");
    let key = setup
        .mounts
        .mounts()
        .unwrap()
        .into_iter()
        .find(|mount| mount.path == disk)
        .unwrap()
        .key();
    // Something else (Import's card check, say) is stuck in I/O on it.
    let (release, held) = std::sync::mpsc::channel::<()>();
    assert_eq!(
        library_index::touch_volume(&key, Duration::from_millis(20), move || held.recv().is_ok()),
        None
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !library_index::volume_not_responding(&key) {
        assert!(Instant::now() < deadline, "never judged stuck");
        std::thread::sleep(Duration::from_millis(10));
    }

    // The monitor still knows the disk by its UUID: not responding, not
    // offline.
    setup.monitor.refresh(RefreshReason::Mounted);
    setup.wait(|event| match event {
        VolumeEvent::Volumes { volumes, .. }
            if volumes.iter().any(|status| {
                status.volume.id == volume_id && status.volume.state == VolumeState::Unresponsive
            }) =>
        {
            Some(())
        }
        _ => None,
    });
    // A folder there is filed under it, not under a new volume.
    let scan = setup.scan(&disk.join("2023"));
    assert_eq!(
        scan.outcome,
        ScanOutcome::VolumeOffline,
        "{:?}",
        scan.message
    );
    assert_eq!(setup.library().volumes().unwrap().len(), volumes_before);
    drop(release);
}
