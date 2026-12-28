//! Offline previews (#227, step 3): the durable store and the background
//! pass, over a fake share made of temporary folders.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use catalog_sqlite::{
    EditCatalog, Flag, Library, LibraryPhoto, LocalPreviews, PhotoFilter, PreviewKind,
    PreviewOrigin, PreviewPolicy, PreviewScope, ScanOutcome, Storage, UNLIMITED_PREVIEW_BUDGET,
    VolumeId, VolumeIdentity, VolumeKind, VolumeState,
};
use develop_settings::{ControlId, DevelopSettings, EditDocument, EditHistory, control};
use library_index::{
    FolderRenderState, IndexConfig, IndexEvent, IndexService, MonitorOptions, Mount, MountSource,
    OfflineConfig, OfflinePreviews, PREVIEW_LONG_EDGE, PassActivity, Reach, RefreshReason,
    ThumbnailStore, VolumeEvent, VolumeMonitor, identity_from_mount, probe_directory,
};

const FIXTURES: [&str; 3] = [
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "pentax-k10d-iso100.pef",
];

const SETTLE: Duration = Duration::from_secs(120);
/// A wait for Develop's read that never ends within a test: a job that
/// waits when it should not never settles.
const NO_WAIT_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Default)]
struct FakeMounts {
    table: Mutex<Vec<Mount>>,
}

impl FakeMounts {
    fn mount(&self, path: &Path) {
        self.table.lock().unwrap().push(Mount {
            path: path.to_path_buf(),
            source: "//user@NAS/photo".to_owned(),
            fs_type: "smbfs".to_owned(),
            read_only: false,
            local: false,
            hidden: false,
            fsid: 0,
        });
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

    fn identify(&self, mount: &Mount) -> VolumeIdentity {
        identity_from_mount(mount)
    }

    fn probe(&self, path: &Path) -> Reach {
        probe_directory(path)
    }
}

struct Setup {
    base: PathBuf,
    share: PathBuf,
    mounts: Arc<FakeMounts>,
    monitor: VolumeMonitor,
    service: IndexService,
    store: ThumbnailStore,
    photos: Vec<LibraryPhoto>,
    fixtures: usize,
}

impl Setup {
    /// A share `smb://nas/photo` with the fixtures in `2024`, scanned once.
    fn new(name: &str) -> Self {
        Self::with_fixtures(name, &FIXTURES)
    }

    /// A share with `fixtures` in `2024`, scanned once.
    fn with_fixtures(name: &str, fixtures: &[&str]) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let base = std::env::temp_dir().join(format!(
            "lysarkiv227s3-offline-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let base = fs::canonicalize(&base).unwrap();
        let share = base.join("Volumes/photo");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
        fs::create_dir_all(share.join("2024")).unwrap();
        for name in fixtures {
            fs::copy(source.join(name), share.join("2024").join(name)).unwrap();
        }
        let mounts = Arc::new(FakeMounts::default());
        mounts.mount(&share);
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
        let store = config.thumbnails();
        let mut setup = Self {
            base,
            share,
            mounts,
            monitor,
            service: IndexService::new(config),
            store,
            photos: Vec::new(),
            fixtures: fixtures.len(),
        };
        setup.scan();
        setup
    }

    /// The fixtures on a disk of this Mac's own (#441).
    fn local(name: &str) -> Self {
        let setup = Self::new(name);
        setup
            .library()
            .bind_volume(
                setup.volume(),
                &VolumeIdentity {
                    kind: Some(VolumeKind::Internal),
                    ..VolumeIdentity::default()
                },
            )
            .unwrap();
        setup
    }

    fn catalog(&self) -> PathBuf {
        self.base.join("catalog.sqlite3")
    }

    fn library(&self) -> Library {
        Library::open(&self.catalog()).unwrap()
    }

    fn volume(&self) -> VolumeId {
        self.photos[0].volume
    }

    fn scan(&mut self) {
        let folder = self.share.join("2024");
        let generation = self.service.scan(&folder);
        loop {
            let event = self
                .service
                .next_event(Duration::from_secs(120))
                .expect("scan event");
            if event.generation() != Some(generation) {
                continue;
            }
            if let IndexEvent::Finished {
                outcome, message, ..
            } = event
            {
                assert_eq!(outcome, ScanOutcome::Completed, "{message:?}");
                break;
            }
        }
        let library = self.library();
        let root = library.find_root(&folder).unwrap().expect("root");
        let mut photos = library
            .photos_in_root(root.id, &PhotoFilter::default())
            .unwrap();
        photos.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        assert_eq!(photos.len(), self.fixtures);
        self.photos = photos;
    }

    fn previews(&self, free_space: fn(&Path) -> Option<u64>) -> OfflinePreviews {
        self.previews_waiting(free_space, library_index::DEVELOP_WAIT_LIMIT)
    }

    /// With `develop_wait_limit` as the longest Render Previews for This
    /// Folder waits for Develop's read of a photo.
    fn previews_waiting(
        &self,
        free_space: fn(&Path) -> Option<u64>,
        develop_wait_limit: Duration,
    ) -> OfflinePreviews {
        let mut config = OfflineConfig::new(self.catalog(), self.store.clone());
        config.scans = Some(self.service.scan_gate());
        config.free_space = free_space;
        config.develop_wait_limit = develop_wait_limit;
        OfflinePreviews::start(config).unwrap()
    }

    fn set_policy(&self, policy: PreviewPolicy) {
        self.library()
            .set_preview_policy(self.volume(), policy, None)
            .unwrap();
    }

    /// Unmounts the share and moves its folder out of the way.
    fn unplug(&self) {
        fs::rename(&self.share, self.base.join("away")).unwrap();
        self.mounts.unmount(&self.share);
        self.monitor.refresh(RefreshReason::Unmounted);
        let volume = self.volume();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            match self.monitor.next_event(remaining).expect("monitor event") {
                VolumeEvent::Volumes { went_offline, .. } if went_offline.contains(&volume) => {
                    break;
                }
                _ => {}
            }
        }
        assert_ne!(
            self.library().volume(volume).unwrap().unwrap().state,
            VolumeState::Online
        );
    }

    /// Puts the share's folder back and mounts it again.
    fn plug_back(&self) {
        fs::rename(self.base.join("away"), &self.share).unwrap();
        self.mounts.mount(&self.share);
        self.monitor.refresh(RefreshReason::Mounted);
        let volume = self.volume();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            match self.monitor.next_event(remaining).expect("monitor event") {
                VolumeEvent::Volumes { came_online, .. } if came_online.contains(&volume) => {
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(
            self.library().volume(volume).unwrap().unwrap().state,
            VolumeState::Online
        );
    }

    fn preview_files(&self) -> usize {
        count_files(&self.store.durable_dir().unwrap().join("previews"))
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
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

fn plenty(_: &Path) -> Option<u64> {
    Some(1_000_000_000_000)
}

fn settle(previews: &OfflinePreviews) {
    previews.poke();
    assert!(previews.wait_settled(SETTLE), "pass did not settle");
}

#[test]
fn thumbnails_of_a_share_are_durable_and_survive_a_cache_purge() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("durable");
    let library = setup.library();
    let usage = library.preview_usage().unwrap();
    let usage = usage.get(&setup.volume()).expect("usage");
    assert_eq!(usage.durable_thumbnails, 3, "{usage:?}");
    assert_eq!(usage.cached_thumbnails, 0);
    // A purge of ~/Library/Caches leaves them.
    assert_eq!(count_files(&setup.base.join("cache")), 0);
    let _ = fs::remove_dir_all(setup.base.join("cache"));
    for photo in &setup.photos {
        let thumbnail = photo.thumbnail.as_ref().expect("thumbnail");
        assert_eq!(thumbnail.storage, Storage::Durable);
        assert!(setup.store.entry_path(thumbnail).is_file());
    }
    // Under Selected (picked) nothing is made until a photo is picked. New
    // drives start on As viewed (#526); older ones may be on Selected.
    setup.set_policy(PreviewPolicy::Selected);
    assert!(
        library
            .stored_preview(&setup.photos[0].id)
            .unwrap()
            .is_none()
    );
    drop(library);
    let previews = setup.previews(plenty);
    settle(&previews);
    assert_eq!(setup.preview_files(), 0);
    setup
        .library()
        .set_flag(std::slice::from_ref(&setup.photos[1].id), Flag::Picked)
        .unwrap();
    settle(&previews);
    assert_eq!(setup.preview_files(), 1);
    let stored = setup
        .library()
        .stored_preview(&setup.photos[1].id)
        .unwrap()
        .expect("picked preview");
    assert_eq!(stored.entry.kind, PreviewKind::Preview);
    assert_eq!(stored.entry.origin, PreviewOrigin::Embedded);
    assert!(stored.entry.width.max(stored.entry.height) <= PREVIEW_LONG_EDGE);
    let status = previews.status();
    let volume = status.volume(setup.volume()).expect("status");
    assert_eq!(volume.offline_previews, 1);
    assert_eq!(volume.pinned, 1);
    assert_eq!(volume.queued, 0);
    // What *All* would add: the other two.
    let all = volume
        .choices
        .iter()
        .find(|choice| choice.policy == PreviewPolicy::All)
        .unwrap();
    assert_eq!((all.pinned, all.missing), (3, 2));
}

#[test]
fn all_makes_every_preview_and_nothing_is_evicted_while_the_share_is_away() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("all");
    let previews = setup.previews(plenty);
    setup.set_policy(PreviewPolicy::All);
    settle(&previews);
    assert_eq!(setup.preview_files(), 3);
    for photo in &setup.photos {
        let view = previews.stored_view(&photo.path).expect("stored view");
        assert!(view.current);
        assert!(view.file.is_file());
        let image = image::open(&view.file).expect("jpeg");
        assert_eq!(
            (image.width(), image.height()),
            (view.entry.width, view.entry.height)
        );
    }

    setup.unplug();
    // Unpinned and over a zero budget, but the share is away.
    setup.set_policy(PreviewPolicy::Viewed);
    setup.library().set_preview_budget(0).unwrap();
    settle(&previews);
    assert_eq!(setup.preview_files(), 3);
    assert!(
        previews
            .stored_view(&setup.photos[0].path)
            .expect("offline view")
            .current
    );
    // Free Space Now does evict them.
    previews.free_space_now();
    assert!(previews.wait_settled(SETTLE));
    assert_eq!(setup.preview_files(), 0);
    assert_eq!(previews.status().evicted, 3);
}

#[test]
fn eviction_is_least_recently_shown_first_and_never_pinned() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("lru");
    let previews = setup.previews(plenty);
    setup.set_policy(PreviewPolicy::All);
    settle(&previews);
    let ids: Vec<_> = setup.photos.iter().map(|photo| photo.id.clone()).collect();
    let mut library = setup.library();
    let size = |library: &Library, index: usize| {
        library
            .stored_preview(&ids[index])
            .unwrap()
            .expect("preview")
            .entry
            .byte_size
    };
    // Shown: 1 long ago, 2 a while ago, 0 just now.
    library
        .mark_previews_shown(std::slice::from_ref(&ids[1]), 1_000)
        .unwrap();
    library
        .mark_previews_shown(std::slice::from_ref(&ids[2]), 2_000)
        .unwrap();
    library
        .mark_previews_shown(std::slice::from_ref(&ids[0]), 3_000)
        .unwrap();
    // Room for 0 and 2 but not 1.
    library
        .set_preview_budget(size(&library, 0) + size(&library, 2))
        .unwrap();
    library
        .set_preview_policy(setup.volume(), PreviewPolicy::Viewed, None)
        .unwrap();
    settle(&previews);
    assert!(library.stored_preview(&ids[0]).unwrap().is_some());
    assert!(library.stored_preview(&ids[1]).unwrap().is_none());
    assert!(library.stored_preview(&ids[2]).unwrap().is_some());

    // A pinned (picked) preview stays even with no budget at all.
    library
        .set_flag(std::slice::from_ref(&ids[2]), Flag::Picked)
        .unwrap();
    library
        .set_preview_policy(setup.volume(), PreviewPolicy::Selected, None)
        .unwrap();
    library.set_preview_budget(0).unwrap();
    settle(&previews);
    assert!(library.stored_preview(&ids[0]).unwrap().is_none());
    assert!(library.stored_preview(&ids[2]).unwrap().is_some());
    assert_eq!(setup.preview_files(), 1);

    // Discarding removes even a pinned one; the pass makes it again.
    previews.discard(PreviewScope::Volume(setup.volume()));
    assert!(previews.wait_settled(SETTLE));
    assert!(library.stored_preview(&ids[2]).unwrap().is_some());
    assert_eq!(setup.preview_files(), 1);
}

static FREE: AtomicU64 = AtomicU64::new(0);

fn scarce(_: &Path) -> Option<u64> {
    Some(FREE.load(Ordering::Relaxed))
}

#[test]
fn the_pass_stops_when_this_mac_is_low_on_disk() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("disk");
    FREE.store(5_000_000_000, Ordering::Relaxed);
    let previews = setup.previews(scarce);
    setup.set_policy(PreviewPolicy::All);
    settle(&previews);
    assert_eq!(setup.preview_files(), 0);
    let status = previews.status();
    assert_eq!(status.activity, PassActivity::LowDisk);
    assert!(status.message.as_deref().unwrap_or("").contains("10 GB"));
    assert_eq!(status.volume(setup.volume()).unwrap().queued, 3);
    FREE.store(50_000_000_000, Ordering::Relaxed);
    settle(&previews);
    assert_eq!(setup.preview_files(), 3);
    assert_eq!(previews.status().activity, PassActivity::Idle);
}

#[test]
fn a_shown_photo_keeps_the_stand_in_it_was_shown_with() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("viewed");
    let previews = setup.previews(plenty);
    setup.set_policy(PreviewPolicy::Viewed);
    settle(&previews);
    assert_eq!(setup.preview_files(), 0);
    let photo = &setup.photos[0];
    let (width, height) = (300_u32, 200_u32);
    previews.capture(
        &photo.path,
        width,
        height,
        vec![128; (width * height * 4) as usize],
    );
    previews.shown(&photo.path);
    assert!(previews.wait_settled(SETTLE));
    let stored = setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("viewed preview");
    assert_eq!((stored.entry.width, stored.entry.height), (width, height));
    assert!(stored.last_shown_unix_ms.is_some());
    assert!(previews.stored_view(&photo.path).expect("view").current);
    // Not Offline: shown photos make none.
    setup.set_policy(PreviewPolicy::None);
    let other = &setup.photos[1];
    previews.capture(
        &other.path,
        width,
        height,
        vec![0; (width * height * 4) as usize],
    );
    previews.shown(&other.path);
    assert!(previews.wait_settled(SETTLE));
    assert!(setup.library().stored_preview(&other.id).unwrap().is_none());
}

fn save_exposure(setup: &Setup, photo: &LibraryPhoto, exposure: f32) {
    let mut edits = EditCatalog::open(&setup.catalog()).unwrap();
    let spec = control(ControlId::EXPOSURE.as_str()).expect("exposure");
    let mut document = EditDocument::new(DevelopSettings::default(), EditHistory::new(50));
    document.preview(spec, exposure).expect("preview");
    assert!(document.commit_control(spec));
    edits.save(&photo.id, &document).unwrap();
}

fn show(previews: &OfflinePreviews, photo: &LibraryPhoto) {
    let (width, height) = (300_u32, 200_u32);
    previews.capture(
        &photo.path,
        width,
        height,
        vec![128; (width * height * 4) as usize],
    );
    previews.shown(&photo.path);
    assert!(previews.wait_settled(SETTLE));
}

/// Photos on this Mac (#441): by default a photo shown large keeps its
/// preview, which is redrawn in the background when its edits change.
#[test]
fn a_viewed_photo_on_this_mac_keeps_its_preview_and_follows_its_edits() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::local("local-viewed");
    assert_eq!(
        setup.library().local_previews().unwrap(),
        LocalPreviews::Viewed
    );
    let previews = setup.previews(plenty);
    settle(&previews);
    assert_eq!(setup.preview_files(), 0, "none until a photo is viewed");
    let photo = &setup.photos[1];
    assert!(previews.may_keep(&photo.path));
    show(&previews, photo);
    let stored = setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("viewed preview");
    assert_eq!(stored.entry.origin, PreviewOrigin::Embedded);
    assert!(previews.stored_view(&photo.path).expect("view").current);
    settle(&previews);
    let status = previews.status();
    assert!(status.volumes.is_empty(), "not an offline volume");
    assert_eq!(
        (status.local.photos, status.local.previews),
        (3, 1),
        "{:?}",
        status.local
    );
    assert_eq!(status.unpinned_bytes, stored.entry.byte_size);
    // Thumbnails stay where they were: only offline volumes' move.
    assert_eq!(status.moved_thumbnails, 0);

    save_exposure(&setup, photo, 0.5);
    assert!(!previews.stored_view(&photo.path).expect("view").current);
    settle(&previews);
    let redrawn = setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("redrawn");
    assert_eq!(redrawn.entry.origin, PreviewOrigin::Developed);
    assert!(!redrawn.stale);
    assert!(previews.stored_view(&photo.path).expect("view").current);
    assert_eq!(setup.preview_files(), 1, "the old one is deleted");

    // Shown before its stand-in is handed over: read from the file.
    let first = &setup.photos[0];
    previews.shown(&first.path);
    assert!(previews.wait_settled(SETTLE));
    let read = setup
        .library()
        .stored_preview(&first.id)
        .unwrap()
        .expect("read from the file");
    assert_eq!(read.entry.origin, PreviewOrigin::Embedded);
    assert_eq!(previews.status().local.previews, 2);

    // Off: shown photos make none, and their stand-ins are not kept.
    setup
        .library()
        .set_local_previews(LocalPreviews::Off)
        .unwrap();
    settle(&previews);
    let other = &setup.photos[2];
    assert!(!previews.may_keep(&other.path));
    previews.shown(&other.path);
    assert!(previews.wait_settled(SETTLE));
    assert!(setup.library().stored_preview(&other.id).unwrap().is_none());
    assert_eq!(previews.status().local.previews, 2, "made before, kept");
}

/// A photo open in Develop (#526): its preview waits for Develop's read
/// of the RAW and is then its developed look at the screen's size, made
/// from that read, in place of the camera's preview it had. An edit makes
/// it stale at once, and it is made again once the edits stop.
#[test]
fn a_photo_open_in_develop_gets_its_developed_look_from_that_read() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::local("develop-decoded");
    let previews = setup.previews(plenty);
    previews.set_long_edge(3000);
    settle(&previews);
    let photo = &setup.photos[2];
    show(&previews, photo);
    let embedded = setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("the camera's preview, as before");
    assert_eq!(embedded.entry.origin, PreviewOrigin::Embedded);

    previews.set_develop_photo(Some(&photo.path));
    previews.shown(&photo.path);
    assert!(previews.wait_settled(SETTLE));
    let made = previews.status().made;
    let camera = raw_loader::RawDecoder.decode(&photo.path).expect("decode");
    let process = DevelopSettings::default()
        .to_edit_parameters()
        .expect("edits")
        .process;
    let mosaic = Arc::new(raw_loader::MosaicSource::for_process(camera, process).expect("mosaic"));
    // Nothing reads the file from here on.
    let away = setup.base.join("away.pef");
    fs::rename(&photo.path, &away).unwrap();
    previews.develop_decoded(&photo.path, &mosaic);
    assert!(previews.wait_settled(SETTLE));
    let developed = setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("developed");
    assert_eq!(developed.entry.origin, PreviewOrigin::Developed);
    assert_eq!(developed.entry.width.max(developed.entry.height), 3000);
    assert!(!developed.stale);
    let view = previews.stored_view(&photo.path).expect("view");
    assert!(
        view.current,
        "an unedited photo's developed look is current"
    );
    assert_eq!(setup.preview_files(), 1, "the camera's preview is replaced");
    assert_eq!(previews.status().made, made + 1);
    // Shown again: nothing to make.
    previews.develop_decoded(&photo.path, &mosaic);
    assert!(previews.wait_settled(SETTLE));
    assert_eq!(previews.status().made, made + 1);

    save_exposure(&setup, photo, 0.5);
    previews.edited(&photo.path);
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    while !setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("kept")
        .stale
    {
        assert!(std::time::Instant::now() < deadline, "not stale at once");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!previews.stored_view(&photo.path).expect("view").current);
    assert!(!previews.settled(), "made again once the edits stop");
    assert!(previews.wait_settled(SETTLE));
    let redrawn = setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("redrawn");
    assert!(!redrawn.stale);
    assert_ne!(redrawn.entry.cache_key, developed.entry.cache_key);
    assert!(previews.stored_view(&photo.path).expect("view").current);
    fs::rename(&away, &photo.path).unwrap();
}

/// *All photos* (#441) makes every local photo's preview in the background
/// while the budget has room; Clear Previews… deletes them.
#[test]
fn all_photos_on_this_mac_fill_the_budget_and_clear_deletes_them() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::local("local-all");
    let previews = setup.previews(plenty);
    let mut library = setup.library();
    library
        .set_preview_budget(UNLIMITED_PREVIEW_BUDGET)
        .unwrap();
    library.set_local_previews(LocalPreviews::All).unwrap();
    settle(&previews);
    assert_eq!(setup.preview_files(), 3);
    let status = previews.status();
    assert_eq!(status.local.previews, 3);
    assert_eq!(status.unpinned_bytes, status.local.bytes);
    assert_eq!(status.evicted, 0);

    // Room for two: the least recently shown goes, and none is made again.
    let ids: Vec<_> = setup.photos.iter().map(|photo| photo.id.clone()).collect();
    for (at, id) in ids.iter().enumerate() {
        library
            .mark_previews_shown(std::slice::from_ref(id), 1_000 * (at as i64 + 1))
            .unwrap();
    }
    let size = |index: usize| {
        library
            .stored_preview(&ids[index])
            .unwrap()
            .expect("preview")
            .entry
            .byte_size
    };
    let two = size(1) + size(2);
    library.set_preview_budget(two).unwrap();
    settle(&previews);
    assert!(library.stored_preview(&ids[0]).unwrap().is_none());
    assert_eq!(setup.preview_files(), 2);
    settle(&previews);
    assert_eq!(setup.preview_files(), 2, "no evict and make again");

    previews.clear_unpinned();
    assert!(previews.wait_settled(SETTLE));
    assert_eq!(setup.preview_files(), 0);
    assert_eq!(previews.status().local.previews, 0);
}

/// Clear Previews… asked for while a scan holds the pass is done once the
/// scan ends, not dropped with the pass that waited.
#[test]
fn clear_previews_waits_out_a_scan() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::local("clear-scan");
    let previews = setup.previews(plenty);
    let mut library = setup.library();
    library
        .set_preview_budget(UNLIMITED_PREVIEW_BUDGET)
        .unwrap();
    library.set_local_previews(LocalPreviews::All).unwrap();
    settle(&previews);
    assert_eq!(setup.preview_files(), 3);

    let scan = setup.service.scan_gate().hold();
    previews.clear_unpinned();
    let deadline = std::time::Instant::now() + SETTLE;
    while previews.status().activity != PassActivity::WaitingForScan {
        assert!(std::time::Instant::now() < deadline, "the pass waits");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(setup.preview_files(), 3);
    assert!(!previews.settled(), "the clear is still to do");
    drop(scan);
    assert!(previews.wait_settled(SETTLE));
    assert_eq!(setup.preview_files(), 0);
}

/// A catalog that cannot be read while Free Space Now is pending makes the
/// pass wait before trying again, not fail over and over; the request
/// runs once the catalog reads again.
#[test]
fn a_failing_catalog_holds_free_space_now_without_spinning() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("failing");
    let published = Arc::new(AtomicU64::new(0));
    let mut config = OfflineConfig::new(setup.catalog(), setup.store.clone());
    config.free_space = plenty;
    let counter = Arc::clone(&published);
    config.notify = Some(Arc::new(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    }));
    let previews = OfflinePreviews::start(config).unwrap();
    settle(&previews);
    let raw = rusqlite::Connection::open(setup.catalog()).unwrap();
    // A value no version of the app writes: the catalog reads as corrupt.
    raw.execute_batch("PRAGMA ignore_check_constraints = ON")
        .unwrap();
    raw.execute("UPDATE volumes SET preview_policy = 'bogus'", [])
        .unwrap();
    let before = published.load(Ordering::Relaxed);
    previews.free_space_now();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(previews.status().activity, PassActivity::Failed);
    let failures = published.load(Ordering::Relaxed) - before;
    assert!(failures <= 3, "{failures} passes in a second");
    assert!(!previews.settled(), "Free Space Now is still to do");
    raw.execute("UPDATE volumes SET preview_policy = 'selected'", [])
        .unwrap();
    assert!(previews.wait_settled(SETTLE));
    assert_eq!(previews.status().activity, PassActivity::Idle);
}

#[test]
fn clear_previews_keeps_pinned_ones() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("clear-pinned");
    let previews = setup.previews(plenty);
    setup.set_policy(PreviewPolicy::All);
    settle(&previews);
    assert_eq!(setup.preview_files(), 3);
    previews.clear_unpinned();
    assert!(previews.wait_settled(SETTLE));
    assert_eq!(setup.preview_files(), 3);
}

#[test]
fn an_edit_made_offline_makes_the_preview_stale_until_the_share_is_back() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("stale");
    let previews = setup.previews(plenty);
    setup.set_policy(PreviewPolicy::All);
    settle(&previews);
    setup.unplug();
    let photo = &setup.photos[1];
    let mut edits = EditCatalog::open(&setup.catalog()).unwrap();
    let spec = control(ControlId::EXPOSURE.as_str()).expect("exposure");
    let mut document = EditDocument::new(DevelopSettings::default(), EditHistory::new(50));
    document.preview(spec, 0.5).expect("preview");
    assert!(document.commit_control(spec));
    edits.save(&photo.id, &document).unwrap();
    drop(edits);
    settle(&previews);
    let stored = setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("kept");
    assert!(stored.stale);
    assert_eq!(stored.entry.origin, PreviewOrigin::Embedded);
    let view = previews.stored_view(&photo.path).expect("view");
    assert!(!view.current);
    assert_eq!(previews.status().volume(setup.volume()).unwrap().stale, 1);
}

/// A camera profile (#254) installed after a photo's developed offline
/// preview was made makes it out of date, by the photo's own camera: the
/// pass makes a new one keyed on the installed file.
#[test]
fn a_profile_installed_later_makes_the_developed_preview_out_of_date() {
    require_raw_fixtures!(FIXTURES);
    let profiles = std::env::temp_dir().join(format!(
        "lysarkiv254-offline-profiles-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&profiles);
    fs::create_dir_all(&profiles).unwrap();
    camera_profiles::set_dirs(vec![profiles.clone()]);
    let setup = Setup::new("profile");
    let photo = &setup.photos[0];
    let camera = library_index::photo_camera(photo.metadata.as_ref()).expect("the camera");
    let mut settings = DevelopSettings::default();
    settings.adjustments.light.exposure_ev = 0.5;
    settings.adjustments.profile = develop_settings::ProfileAdjustments::named("Lysarkiv Offline");
    let without = settings.resolved_render_key_for(Some(&camera));
    let document = EditDocument::new(settings.clone(), EditHistory::new(50));
    EditCatalog::open(&setup.catalog())
        .unwrap()
        .save(&photo.id, &document)
        .unwrap();
    let previews = setup.previews(plenty);
    setup.set_policy(PreviewPolicy::All);
    settle(&previews);
    let missing = setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("developed preview");
    assert_eq!(missing.entry.origin, PreviewOrigin::Developed);
    assert!(previews.stored_view(&photo.path).expect("view").current);

    let parts = camera_profiles::synthetic_parts("Lysarkiv Offline", &camera, 1.0);
    fs::write(profiles.join("offline.dcp"), camera_profiles::write(&parts)).unwrap();
    let deadline = std::time::Instant::now() + SETTLE;
    while settings
        .settled_render_key_for(Some(&camera))
        .is_none_or(|key| key == without)
    {
        assert!(std::time::Instant::now() < deadline, "never resolved");
        camera_profiles::refresh();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !previews.stored_view(&photo.path).expect("view").current,
        "keyed on the photo's camera"
    );
    settle(&previews);
    let installed = setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("developed preview");
    assert_ne!(installed.entry.cache_key, missing.entry.cache_key);
    assert_ne!(installed.entry.edit_revision, missing.entry.edit_revision);
    assert!(previews.stored_view(&photo.path).expect("view").current);
    let _ = fs::remove_dir_all(&profiles);
}

/// A photo the indexer reads but whose file has no embedded preview (#291),
/// Apple's ProRAW here: its offline preview is developed with the defaults,
/// its developed thumbnail (made when the grid showed it) moves to the
/// durable store with the others and is kept, and with the share away and
/// no preview it stands in as the thumbnail.
#[test]
fn a_photo_without_an_embedded_preview_is_developed_offline_too() {
    require_raw_fixtures!(["apple-iphone-16-pro-max-proraw.dng"]);
    let setup = Setup::with_fixtures("unpreviewed", &["apple-iphone-16-pro-max-proraw.dng"]);
    let photo = &setup.photos[0];
    assert_eq!(photo.index_state, catalog_sqlite::IndexState::Indexed);
    assert!(photo.thumbnail.is_none(), "no embedded preview");
    assert!(library_index::photo_develops_without_preview(photo));
    let fingerprint = photo.fingerprint.clone().expect("fingerprint");
    let defaults = DevelopSettings::default();
    let camera = library_index::photo_camera(photo.metadata.as_ref());
    let render_key = defaults.resolved_render_key_for(camera.as_deref());
    // What the grid's renderer makes and stores (the desktop app).
    let key = library_index::developed_key(&photo.id, &fingerprint, &render_key);
    let image = library_index::render_developed(
        library_index::DevelopedSource::File(&photo.path),
        &defaults,
        &render_core::RenderControl::default(),
    )
    .expect("develops");
    assert_eq!(
        image.width().max(image.height()),
        library_index::THUMBNAIL_LONG_EDGE
    );
    setup.store.write_developed(&key, &image).unwrap();

    let previews = setup.previews(plenty);
    setup.set_policy(PreviewPolicy::All);
    settle(&previews);
    let stored = setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("a developed preview");
    assert_eq!(stored.entry.origin, PreviewOrigin::Developed);
    assert_eq!(
        stored.entry.width.max(stored.entry.height),
        PREVIEW_LONG_EDGE
    );
    assert!(previews.stored_view(&photo.path).expect("view").current);
    assert!(
        setup
            .store
            .developed_path_in(Storage::Durable, &key)
            .is_file(),
        "its developed thumbnail is durable, and kept"
    );
    assert!(
        !setup
            .store
            .developed_path_in(Storage::Cache, &key)
            .is_file()
    );

    setup.unplug();
    setup.set_policy(PreviewPolicy::Viewed);
    setup.library().set_preview_budget(0).unwrap();
    previews.free_space_now();
    assert!(previews.wait_settled(SETTLE));
    assert_eq!(setup.preview_files(), 0);
    let (_, entry, pixels) = previews
        .offline_thumbnail(&photo.path)
        .expect("the developed thumbnail stands in");
    assert_eq!(entry.origin, PreviewOrigin::Developed);
    assert_eq!((pixels.width, pixels.height), image.dimensions());
}

/// The look of a photo with no embedded preview changes while its share is
/// away (here its settings, as a sync or a process update would): the new
/// developed thumbnail cannot be made, so its last one stays in the durable
/// store and stands in (#291 review), until the new one is made. Mounting
/// the share for a moment, with nothing shown, does not make it, so the
/// last one stays then too. Records of photos that are gone are deleted.
#[test]
fn a_photo_without_an_embedded_preview_keeps_its_last_thumbnail_while_away() {
    require_raw_fixtures!(["apple-iphone-16-pro-max-proraw.dng"]);
    let setup = Setup::with_fixtures("unpreviewed-away", &["apple-iphone-16-pro-max-proraw.dng"]);
    let photo = &setup.photos[0];
    let fingerprint = photo.fingerprint.clone().expect("fingerprint");
    let camera = library_index::photo_camera(photo.metadata.as_ref());
    let develop = |settings: &DevelopSettings| {
        let render_key = settings.resolved_render_key_for(camera.as_deref());
        let key = library_index::developed_key(&photo.id, &fingerprint, &render_key);
        let image = library_index::render_developed(
            library_index::DevelopedSource::File(&photo.path),
            settings,
            &render_core::RenderControl::default(),
        )
        .expect("develops");
        // What the grid's renderer does.
        setup.store.write_developed(&key, &image).unwrap();
        let entry = library_index::developed_entry(&key, &fingerprint, &render_key);
        setup.store.remember_developed(&photo.id, &entry).unwrap();
        (key, image)
    };
    let (old, image) = develop(&DevelopSettings::default());
    // A record of a photo no longer in the catalog.
    let gone = catalog_sqlite::PhotoId::from_catalog("gone");
    setup
        .store
        .remember_developed(
            &gone,
            &library_index::developed_entry(&old, "fp", &DevelopSettings::default().render_key()),
        )
        .unwrap();
    assert!(setup.store.last_developed(&gone).is_some());
    std::thread::sleep(Duration::from_millis(20));
    let previews = setup.previews(plenty);
    setup.set_policy(PreviewPolicy::Viewed);
    settle(&previews);
    let durable = |key: &str| setup.store.developed_path_in(Storage::Durable, key);
    assert!(durable(&old).is_file(), "moved to the durable store");
    assert!(setup.store.last_developed(&gone).is_none(), "forgotten");
    assert_eq!(
        setup
            .store
            .last_developed(&photo.id)
            .map(|entry| entry.cache_key),
        Some(old.clone()),
        "its own record is kept"
    );

    setup.unplug();
    let mut edited = DevelopSettings::default();
    edited.adjustments.light.exposure_ev = 0.5;
    EditCatalog::open(&setup.catalog())
        .unwrap()
        .save(
            &photo.id,
            &EditDocument::new(edited.clone(), EditHistory::new(50)),
        )
        .unwrap();
    settle(&previews);
    assert!(
        durable(&old).is_file(),
        "kept while the new one is not made"
    );
    let (_, entry, pixels) = previews
        .offline_thumbnail(&photo.path)
        .expect("the last developed thumbnail stands in");
    assert_eq!(entry.origin, PreviewOrigin::Developed);
    assert_eq!(entry.cache_key, old);
    assert_eq!((pixels.width, pixels.height), image.dimensions());

    // Mounted for a while with nothing shown, then away again: the new
    // look was not made, so the last one is still there.
    setup.plug_back();
    settle(&previews);
    assert!(durable(&old).is_file(), "kept while mounted");
    setup.unplug();
    settle(&previews);
    let (_, entry, _) = previews
        .offline_thumbnail(&photo.path)
        .expect("the last developed thumbnail still stands in");
    assert_eq!(entry.cache_key, old);

    // Its replacement made (the share back for a moment): the old one goes.
    let away = setup.base.join("away");
    let photo_away = away.join("2024").join(&photo.file_name);
    let new = {
        let render_key = edited.resolved_render_key_for(camera.as_deref());
        let key = library_index::developed_key(&photo.id, &fingerprint, &render_key);
        let image = library_index::render_developed(
            library_index::DevelopedSource::File(&photo_away),
            &edited,
            &render_core::RenderControl::default(),
        )
        .expect("develops");
        setup.store.write_developed(&key, &image).unwrap();
        let entry = library_index::developed_entry(&key, &fingerprint, &render_key);
        setup.store.remember_developed(&photo.id, &entry).unwrap();
        key
    };
    settle(&previews);
    assert!(durable(&new).is_file());
    assert!(!durable(&old).is_file(), "replaced");
    let (_, entry, _) = previews
        .offline_thumbnail(&photo.path)
        .expect("the new one stands in");
    assert_eq!(entry.cache_key, new);
}

/// Render Previews for This Folder (#526): makes each photo's developed
/// look at the screen's size, whatever the drive's policy, skips photos
/// whose preview is current, and makes stale ones again.
#[test]
fn render_previews_for_a_folder_makes_missing_and_stale_ones() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("render-folder");
    let previews = setup.previews(plenty);
    previews.set_long_edge(1024);
    settle(&previews);
    assert_eq!(setup.preview_files(), 0, "as viewed: none made yet");
    let folder = setup.share.join("2024");
    save_exposure(&setup, &setup.photos[0], 0.5);

    previews.render_folder(&folder, false);
    assert!(previews.wait_settled(SETTLE));
    let render = previews.status().folder.expect("progress");
    assert_eq!(render.state, FolderRenderState::Finished, "{render:?}");
    assert_eq!((render.photos, render.total), (3, 3));
    assert_eq!((render.done, render.made, render.failed), (3, 3, 0));
    let library = setup.library();
    for photo in &setup.photos {
        let stored = library.stored_preview(&photo.id).unwrap().expect("made");
        assert_eq!(stored.entry.origin, PreviewOrigin::Developed);
        assert_eq!(stored.entry.width.max(stored.entry.height), 1024);
        assert!(!stored.stale);
        assert!(previews.stored_view(&photo.path).expect("view").current);
    }
    assert_eq!(setup.preview_files(), 3);
    settle(&previews);
    assert_eq!(setup.preview_files(), 3, "kept within the budget");

    // Again: every preview is current, nothing to make.
    previews.render_folder(&folder, false);
    assert!(previews.wait_settled(SETTLE));
    let render = previews.status().folder.expect("progress");
    assert_eq!(render.state, FolderRenderState::Finished);
    assert_eq!((render.photos, render.total, render.made), (3, 0, 0));

    // An edit makes one out of date (the pass has not planned since):
    // only that one is made again.
    let photo = &setup.photos[1];
    let before = library.stored_preview(&photo.id).unwrap().expect("kept");
    save_exposure(&setup, photo, -0.5);
    previews.render_folder(&folder, false);
    assert!(previews.wait_settled(SETTLE));
    let render = previews.status().folder.expect("progress");
    assert_eq!((render.total, render.made), (1, 1), "{render:?}");
    let after = library.stored_preview(&photo.id).unwrap().expect("made");
    assert!(!after.stale);
    assert_ne!(after.entry.cache_key, before.entry.cache_key);

    previews.dismiss_folder_render();
    assert_eq!(previews.status().folder, None);
}

/// Render Previews for This Folder stops when asked, keeps what it made,
/// and goes on from there when asked again. A drive that is not connected
/// ends it with a message.
#[test]
fn render_previews_for_a_folder_can_be_stopped() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("render-folder-stop");
    let previews = setup.previews(plenty);
    previews.set_long_edge(1024);
    settle(&previews);
    let folder = setup.share.join("2024");

    previews.render_folder(&folder, false);
    let deadline = std::time::Instant::now() + SETTLE;
    while previews
        .folder_render()
        .is_none_or(|render| render.made == 0)
    {
        assert!(std::time::Instant::now() < deadline, "the first preview");
        std::thread::sleep(Duration::from_millis(2));
    }
    previews.stop_folder_render();
    assert!(previews.wait_settled(SETTLE));
    let render = previews.status().folder.expect("progress");
    assert_eq!(render.state, FolderRenderState::Stopped, "{render:?}");
    assert!(render.made < 3, "{render:?}");
    assert_eq!(
        setup.preview_files() as u64,
        render.made,
        "what it made stays"
    );

    previews.render_folder(&folder, false);
    assert!(previews.wait_settled(SETTLE));
    let rest = previews.status().folder.expect("progress");
    assert_eq!(rest.state, FolderRenderState::Finished);
    assert_eq!((rest.total, rest.made), (3 - render.made, 3 - render.made));
    assert_eq!(setup.preview_files(), 3);

    setup.unplug();
    previews.render_folder(&folder, false);
    assert!(previews.wait_settled(SETTLE));
    let away = previews.status().folder.expect("progress");
    assert_eq!(away.state, FolderRenderState::Ended);
    assert!(
        away.message
            .as_deref()
            .is_some_and(|message| message.ends_with("is not connected.")),
        "{away:?}"
    );
    setup.plug_back();
}

/// Render Previews for This Folder and a photo Develop is reading (#526):
/// the other photos go first, then the job waits for that read, which
/// makes the preview, and neither renders it again nor reads its file.
#[test]
fn render_previews_for_a_folder_waits_for_develops_read() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("render-folder-develop");
    let previews = setup.previews_waiting(plenty, NO_WAIT_LIMIT);
    previews.set_long_edge(1024);
    settle(&previews);
    let made = previews.status().made;
    let folder = setup.share.join("2024");
    let photo = &setup.photos[0];
    let camera = raw_loader::RawDecoder.decode(&photo.path).expect("decode");
    let process = DevelopSettings::default()
        .to_edit_parameters()
        .expect("edits")
        .process;
    let mosaic = Arc::new(raw_loader::MosaicSource::for_process(camera, process).expect("mosaic"));
    // Develop opens it and reads it; nothing reads the file from here on.
    previews.set_develop_photo(Some(&photo.path));
    previews.set_develop_reading(Some(&photo.path));
    let away = setup.base.join("away.raf");
    fs::rename(&photo.path, &away).unwrap();

    previews.render_folder(&folder, false);
    let deadline = std::time::Instant::now() + SETTLE;
    while previews
        .folder_render()
        .is_none_or(|render| render.done < 2)
    {
        assert!(std::time::Instant::now() < deadline, "the other photos");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(300));
    let waiting = previews.folder_render().expect("progress");
    assert_eq!(waiting.state, FolderRenderState::Running, "{waiting:?}");
    assert_eq!((waiting.done, waiting.made, waiting.failed), (2, 2, 0));
    assert!(setup.library().stored_preview(&photo.id).unwrap().is_none());

    previews.develop_decoded(&photo.path, &mosaic);
    assert!(previews.wait_settled(SETTLE));
    let render = previews.status().folder.expect("progress");
    assert_eq!(render.state, FolderRenderState::Finished, "{render:?}");
    assert_eq!((render.done, render.made, render.failed), (3, 2, 0));
    assert_eq!(
        (render.develop_waits, render.develop_waits_given_up),
        (1, 0),
        "{render:?}"
    );
    let stored = setup
        .library()
        .stored_preview(&photo.id)
        .unwrap()
        .expect("made from Develop's read");
    assert_eq!(stored.entry.origin, PreviewOrigin::Developed);
    assert!(!stored.stale);
    assert_eq!(previews.status().made, made + 3, "each made once");
    fs::rename(&away, &photo.path).unwrap();
}

/// Render Previews for This Folder never waits on a photo Develop is not
/// reading (#526): one open in the Loupe, which holds its read, is made
/// from its file at once, and so is one whose read is reported as ended
/// without a decode (as when it fails). One Develop says it reads but
/// never hands over is made from its file once the wait limit is reached.
/// The counts of waits show this, whatever the machine's speed: where the
/// job must not wait the limit is a day, so a wrong wait never settles.
#[test]
fn render_previews_for_a_folder_waits_only_for_a_read_under_way() {
    require_raw_fixtures!(FIXTURES);
    let setup = Setup::new("render-folder-no-read");
    let folder = setup.share.join("2024");
    let last = &setup.photos[2];
    let finish = |previews: &OfflinePreviews, what: &str| {
        assert!(previews.wait_settled(SETTLE), "{what}");
        let render = previews.status().folder.expect("progress");
        assert_eq!(
            render.state,
            FolderRenderState::Finished,
            "{what}: {render:?}"
        );
        assert_eq!((render.made, render.failed), (3, 0), "{what}: {render:?}");
        render
    };
    let discard = |previews: &OfflinePreviews| {
        previews.discard(catalog_sqlite::PreviewScope::Volume(setup.volume()));
        assert!(previews.wait_settled(SETTLE));
        assert_eq!(setup.preview_files(), 0);
    };

    let previews = setup.previews_waiting(plenty, NO_WAIT_LIMIT);
    previews.set_long_edge(1024);
    settle(&previews);

    // The Loupe holds its read: the photo is open, nothing reads it.
    previews.set_develop_photo(Some(&last.path));
    previews.render_folder(&folder, false);
    let render = finish(&previews, "the Loupe's photo");
    assert_eq!(
        (render.develop_waits, render.develop_waits_given_up),
        (0, 0),
        "the Loupe's photo: {render:?}"
    );

    // Develop's read starts, the job waits, and the read ends without a
    // decode: the job stops waiting and reads the file.
    discard(&previews);
    previews.set_develop_reading(Some(&last.path));
    previews.render_folder(&folder, false);
    let deadline = std::time::Instant::now() + SETTLE;
    while previews
        .folder_render()
        .is_none_or(|render| render.develop_waits < 1)
    {
        assert!(std::time::Instant::now() < deadline, "the wait");
        std::thread::sleep(Duration::from_millis(10));
    }
    let waiting = previews.folder_render().expect("progress");
    assert_eq!(waiting.state, FolderRenderState::Running, "{waiting:?}");
    assert_eq!(waiting.done, 2, "{waiting:?}");
    previews.set_develop_reading(None);
    let render = finish(&previews, "a read that ended");
    assert_eq!(
        (render.develop_waits, render.develop_waits_given_up),
        (1, 0),
        "a read that ended: {render:?}"
    );
    drop(previews);

    // Develop says it reads and never hands over: at the limit, the file
    // is read.
    let previews = setup.previews_waiting(plenty, Duration::from_millis(200));
    previews.set_long_edge(1024);
    settle(&previews);
    discard(&previews);
    previews.set_develop_photo(Some(&last.path));
    previews.set_develop_reading(Some(&last.path));
    previews.render_folder(&folder, false);
    let render = finish(&previews, "a read never handed over");
    assert_eq!(
        (render.develop_waits, render.develop_waits_given_up),
        (1, 1),
        "a read never handed over: {render:?}"
    );
}
