//! Importing a Lightroom catalog whose roots are on a volume that is not
//! connected (#227 step 5): the roots become catalogued folders, the
//! photos import as offline under the volume, a re-import changes nothing,
//! and their thumbnails come from Lightroom's previews.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    Availability, Flag, IndexState, Library, PhotoFilter, PreviewKind, PreviewOrigin,
    PreviewPolicy, VolumeKind, VolumeState,
};
use library_index::{THUMBNAIL_LONG_EDGE, ThumbnailStore};
use lightroom_import::roots::offline_volumes;
use lightroom_import::synthetic::{self, OfflineFixture};
use lightroom_import::thumbnails::{self, LightroomThumbnails};
use lightroom_import::{Catalog, Found, Plan, Policy};

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "lysarkiv227s5-offline-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical"))
    }

    fn catalog(&self) -> PathBuf {
        self.0.join("archive.sqlite3")
    }

    fn library(&self) -> Library {
        Library::open(&self.catalog()).expect("library")
    }

    fn store(&self) -> ThumbnailStore {
        ThumbnailStore::new(&self.0.join("cache"))
            .with_durable(&library_index::preview_store_dir(&self.catalog()))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every file under `directory`, recursively, with its bytes.
fn files(directory: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).expect("list") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                found.insert(path.clone(), fs::read(&path).expect("read"));
            }
        }
    }
    found
}

fn lightroom_files(fixture: &OfflineFixture) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = files(&lightroom_import::previews_beside(&fixture.catalog));
    found.insert(
        fixture.catalog.clone(),
        fs::read(&fixture.catalog).expect("catalog"),
    );
    found
}

fn plan(fixture: &OfflineFixture, library: &Library) -> Plan {
    Plan::new(Catalog::read(&fixture.catalog).expect("read"), library).expect("plan")
}

fn volume_name(fixture: &OfflineFixture) -> String {
    fixture
        .volume
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned()
}

#[test]
fn a_root_on_a_volume_that_is_not_connected_imports_as_offline() {
    let workspace = Workspace::new("import");
    let fixture = synthetic::create_offline(&workspace.0).expect("fixture");
    let before = lightroom_files(&fixture);
    let mut library = workspace.library();

    let plan = plan(&fixture, &library);
    let report = plan.report(Policy::FillEmpty, false);
    assert_eq!(report.matched_offline, 3);
    assert_eq!(report.matched_on_disk, 1);
    assert_eq!(report.missing, 1);
    assert_eq!(report.new_photos, 4);
    let line = |path: &str| {
        report
            .roots
            .iter()
            .find(|root| root.lightroom_path == path)
            .expect("root line")
            .clone()
    };
    let offline = line(&fixture.offline_root);
    assert_eq!(
        offline.offline_volume.as_deref(),
        Some(&*volume_name(&fixture))
    );
    assert_eq!(
        (offline.matched, offline.offline, offline.missing),
        (3, 3, 0)
    );
    assert!(!offline.pinned);
    let gone = line(&fixture.gone_root);
    assert_eq!(gone.offline_volume, None, "the Mac's own disk is connected");
    assert_eq!((gone.matched, gone.missing), (0, 1));
    assert!(
        plan.matches()
            .filter(|found| found.found == Found::Offline)
            .all(|found| found.path.starts_with(&fixture.volume))
    );
    let summary: serde_json::Value =
        serde_json::from_str(&report.summary_json(&[])).expect("summary");
    assert_eq!(summary["matched_offline"], 3);

    let applied = plan
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
    assert_eq!(applied.outcome.created.len(), 4);
    assert_eq!(applied.outcome.roots_added, 2, "the roots with photos");

    let volume = library
        .volumes()
        .expect("volumes")
        .into_iter()
        .find(|volume| volume.mount_path == fixture.volume)
        .expect("a volume for /Volumes/<name>");
    assert_eq!(volume.kind, VolumeKind::Unknown);
    assert_eq!(volume.name, volume_name(&fixture));
    assert_eq!(volume.state, VolumeState::Offline);
    assert!(volume.volume_uuid.is_none() && volume.share_url.is_none());

    let archive = library
        .find_root(&fixture.volume.join("Archive"))
        .expect("find")
        .expect("the offline root is a catalogued folder");
    assert_eq!(archive.volume, volume.id);
    assert!(
        library
            .find_root(&fixture.local_root)
            .expect("find")
            .is_some()
    );
    assert!(
        library.recent_roots(10).expect("recents").is_empty(),
        "imported roots are not Open Recent"
    );
    let photos = library
        .photos_in_root(archive.id, &PhotoFilter::default())
        .expect("photos");
    assert_eq!(photos.len(), 3);
    for photo in &photos {
        assert_eq!(photo.volume, volume.id);
        assert_eq!(photo.availability, Availability::Offline);
        assert_eq!(photo.index_state, IndexState::Pending);
        assert!(photo.identity.is_none() && photo.fingerprint.is_none());
    }
    let picked = photos
        .iter()
        .find(|photo| photo.file_name == "fujifilm-gfx-50r-iso100-compressed.raf")
        .expect("picked");
    assert_eq!(picked.culling.flag, Flag::Picked);
    assert_eq!(picked.culling.rating, 3);
    assert_eq!(
        offline_volumes(&library)
            .expect("offline volumes")
            .iter()
            .map(|volume| volume.id)
            .collect::<Vec<_>>(),
        vec![volume.id]
    );

    // Again: nothing new, and the roots are already catalogued folders.
    let again = plan_again(&fixture, &library);
    let report = again.report(Policy::FillEmpty, false);
    assert_eq!(report.new_photos, 0);
    assert_eq!(report.matched_offline, 0, "now matched in this catalog");
    assert_eq!(report.matched_in_catalog, 3);
    let applied = again
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("apply again");
    assert!(applied.outcome.created.is_empty());
    assert_eq!(applied.outcome.roots_added, 0);
    assert!(applied.outcome.changes.is_empty());
    assert_eq!(library.volumes().expect("volumes").len(), 2);

    assert_eq!(
        lightroom_files(&fixture),
        before,
        "Lightroom's files unchanged"
    );
}

fn plan_again(fixture: &OfflineFixture, library: &Library) -> Plan {
    plan(fixture, library)
}

#[test]
fn an_import_before_roots_were_folders_gains_them_on_a_second_run() {
    let workspace = Workspace::new("upgrade");
    let fixture = synthetic::create_offline(&workspace.0).expect("fixture");
    let mut library = workspace.library();
    let plan = plan(&fixture, &library);
    plan.apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
    // What an import from before this step left: photos, no roots.
    let connection = rusqlite::Connection::open(workspace.catalog()).expect("open");
    connection
        .execute("DELETE FROM library_roots", [])
        .expect("forget roots");
    drop(connection);
    let mut library = workspace.library();
    assert!(
        library
            .find_root(&fixture.local_root)
            .expect("find")
            .is_none()
    );
    let again = plan_again(&fixture, &library);
    let applied = again
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
    assert!(applied.outcome.created.is_empty());
    assert_eq!(applied.outcome.roots_added, 2);
    assert!(
        library
            .find_root(&fixture.local_root)
            .expect("find")
            .is_some()
    );
}

#[test]
fn a_root_can_be_pointed_at_a_volume_that_is_not_connected() {
    let workspace = Workspace::new("pinned");
    let fixture = synthetic::create_offline(&workspace.0).expect("fixture");
    let mut library = workspace.library();
    // The first import creates the volume.
    plan(&fixture, &library)
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
    let volume = offline_volumes(&library).expect("volumes")[0].clone();

    // The gone root is on this Mac's disk: pointing it at the volume
    // imports its photo there, offline.
    let mut plan = plan_again(&fixture, &library);
    let gone = plan
        .roots
        .iter()
        .position(|root| plan.catalog.roots[root.root].absolute_path == fixture.gone_root)
        .expect("gone root");
    plan.remap_to_volume(gone, volume.id, &library)
        .expect("remap");
    assert_eq!(
        plan.root_folder(gone),
        volume.mount_path.join("Offline Gone")
    );
    let report = plan.report(Policy::FillEmpty, false);
    let line = report
        .roots
        .iter()
        .find(|root| root.lightroom_path == fixture.gone_root)
        .expect("line");
    assert!(line.pinned);
    assert_eq!(
        line.offline_volume.as_deref(),
        Some(&*volume.display_name())
    );
    assert_eq!((line.offline, line.missing), (1, 0));
    let applied = plan
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
    assert_eq!(applied.outcome.created.len(), 1);
    assert_eq!(applied.outcome.roots_added, 1);
    let root = library
        .find_root(&volume.mount_path.join("Offline Gone"))
        .expect("find")
        .expect("root");
    assert_eq!(root.volume, volume.id);
    let photo = library
        .photos(&applied.outcome.created)
        .expect("photos")
        .pop()
        .expect("photo");
    assert_eq!(photo.volume, volume.id);
    assert_eq!(photo.availability, Availability::Offline);

    // Choosing a folder again (or resetting) forgets the volume.
    plan.remap(gone, None, &library).expect("reset");
    let report = plan.report(Policy::FillEmpty, false);
    let line = report
        .roots
        .iter()
        .find(|root| root.lightroom_path == fixture.gone_root)
        .expect("line");
    assert!(!line.pinned);
    assert_eq!(line.offline_volume, None);
    assert_eq!(line.missing, 1);
}

#[test]
fn offline_photos_get_thumbnails_from_lightrooms_previews() {
    let workspace = Workspace::new("thumbnails");
    let fixture = synthetic::create_offline(&workspace.0).expect("fixture");
    let before = lightroom_files(&fixture);
    let mut library = workspace.library();
    plan(&fixture, &library)
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
    let work = library.lightroom_thumbnail_work().expect("work");
    assert_eq!(work.len(), 3, "the offline photos, not the one on disk");
    assert!(work.iter().all(|item| item.offline_capable));
    assert!(
        work.iter()
            .all(|item| std::sync::Arc::ptr_eq(&item.catalog_path, &work[0].catalog_path)),
        "the photos of one catalog share its path, not a copy each"
    );

    let store = workspace.store();
    let run = thumbnails::run(&mut library, &store, 2, true).expect("run");
    assert_eq!(run.thumbnails.recorded.len(), 2);
    assert_eq!(run.thumbnails.without_preview.len(), 1, "image 3 has none");
    assert!(run.thumbnails.failed.is_empty());
    // A new drive starts on As viewed (#526), which pins nothing.
    assert_eq!(run.references, 0, "nothing pinned on a new drive");

    let volume = offline_volumes(&library).expect("volumes")[0].id;
    let photos = library.photos(&run.thumbnails.recorded).expect("photos");
    for photo in &photos {
        assert_eq!(photo.volume, volume);
        let entry = photo.thumbnail.as_ref().expect("thumbnail");
        assert_eq!(entry.kind, PreviewKind::Thumbnail);
        assert_eq!(entry.origin, PreviewOrigin::Lightroom);
        assert_eq!(entry.storage, catalog_sqlite::Storage::Durable);
        assert!(entry.width.max(entry.height) <= THUMBNAIL_LONG_EDGE);
        assert!(store.contains(entry));
        let pixels = store.load(entry).expect("load");
        assert_eq!((pixels.width, pixels.height), (entry.width, entry.height));
    }
    let rotated = photos
        .iter()
        .find(|photo| photo.file_name == "fujifilm-x-pro2-iso500-compressed.raf")
        .expect("rotated");
    let entry = rotated.thumbnail.as_ref().expect("thumbnail");
    assert!(entry.height > entry.width, "display orientation");

    // On Selected (picked only), the picked photo is pinned and keeps
    // Lightroom's preview.
    library
        .set_preview_policy(volume, PreviewPolicy::Selected, None)
        .expect("policy");
    let selected = thumbnails::run(&mut library, &store, 2, true).expect("selected");
    assert!(selected.thumbnails.recorded.is_empty());
    assert_eq!(
        selected.references, 1,
        "the picked photo, pinned by the policy"
    );

    // Nothing left to do; a further run makes nothing.
    let again = thumbnails::run(&mut library, &store, 2, true).expect("again");
    assert!(again.thumbnails.recorded.is_empty());
    assert_eq!(again.references, 0);
    assert_eq!(
        lightroom_files(&fixture),
        before,
        "Lightroom's files unchanged"
    );
}

#[test]
fn the_background_task_reports_the_photos_it_gave_thumbnails() {
    let workspace = Workspace::new("task");
    let fixture = synthetic::create_offline(&workspace.0).expect("fixture");
    let mut library = workspace.library();
    plan(&fixture, &library)
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
    let (sender, receiver) = std::sync::mpsc::channel();
    let notify: library_index::Notify = std::sync::Arc::new(move || {
        // Hold the worker at notification so later progress writes can't mask a race.
        let (release, released) = std::sync::mpsc::channel::<()>();
        if sender.send(release).is_ok() {
            let _ = released.recv();
        }
    });
    let mut task =
        LightroomThumbnails::start(workspace.catalog(), workspace.store(), Some(notify), false);
    // Drop the receiver before joining the worker if this test times out.
    let receiver = receiver;
    let mut photos = Vec::new();
    let progress = loop {
        let _release = receiver
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("notified");
        photos.extend(task.try_updates());
        if photos.len() >= 2 {
            break task.progress();
        }
    };
    assert!(photos.iter().all(|photo| photo.thumbnail.is_some()));
    assert_eq!(progress.made, 2);
    assert_eq!(progress.without_preview, 1);
    assert_eq!(progress.queued, 0);
    task.wake();
    task.shutdown();
    assert!(
        library
            .lightroom_thumbnail_work()
            .expect("work")
            .iter()
            .all(|item| item.photo != photos[0].id)
    );
}

/// A mount table with what the test mounts.
#[derive(Default)]
struct FakeMounts(std::sync::Mutex<Vec<library_index::Mount>>);

impl library_index::MountSource for FakeMounts {
    fn mounts(&self) -> std::io::Result<Vec<library_index::Mount>> {
        Ok(self.0.lock().expect("mounts").clone())
    }

    fn identify(&self, mount: &library_index::Mount) -> catalog_sqlite::VolumeIdentity {
        library_index::identity_from_mount(mount)
    }

    fn probe(&self, path: &Path) -> library_index::Reach {
        library_index::probe_directory(path)
    }
}

#[test]
fn the_first_scan_after_the_share_mounts_adopts_the_offline_photos() {
    require_raw_fixtures!(@three);
    use catalog_sqlite::{ScanOutcome, VolumeId};
    use library_index::{
        IndexConfig, IndexEvent, IndexService, MonitorOptions, Mount, RefreshReason, VolumeEvent,
        VolumeMonitor,
    };
    use std::sync::Arc;
    use std::time::Duration;

    let workspace = Workspace::new("adopt");
    let fixture = synthetic::create_offline(&workspace.0).expect("fixture");
    let mut library = workspace.library();
    let applied = plan(&fixture, &library)
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
    let store = workspace.store();
    thumbnails::run(&mut library, &store, 2, false).expect("thumbnails");
    let volume: VolumeId = offline_volumes(&library).expect("volumes")[0].id;
    let before: Vec<_> = library
        .photos(&applied.outcome.created)
        .expect("photos")
        .into_iter()
        .filter(|photo| photo.volume == volume)
        .collect();
    assert_eq!(before.len(), 3);
    let lightroom_thumbnails: Vec<PathBuf> = before
        .iter()
        .filter_map(|photo| photo.thumbnail.as_ref())
        .map(|entry| store.entry_path(entry))
        .collect();
    assert_eq!(lightroom_thumbnails.len(), 2);
    assert!(lightroom_thumbnails.iter().all(|path| path.is_file()));

    // The share mounts (here at a folder standing in for its mount path,
    // as a remount elsewhere would) with the originals in place.
    let share = workspace.0.join("Volumes").join(volume_name(&fixture));
    let raw = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    for file in &fixture.offline_files {
        let target = share.join("Archive").join(file);
        fs::create_dir_all(target.parent().expect("parent")).expect("folder");
        let name = Path::new(file).file_name().expect("name");
        fs::copy(raw.join(name), &target).expect("copy");
    }
    library.set_volume_mount(volume, &share).expect("remount");
    drop(library);
    let mounts = Arc::new(FakeMounts::default());
    mounts.0.lock().expect("mounts").push(Mount {
        path: share.clone(),
        source: "//user@NAS/Archive".to_owned(),
        fs_type: "smbfs".to_owned(),
        read_only: false,
        local: false,
        hidden: false,
        fsid: 0,
    });
    let source: Arc<dyn library_index::MountSource> = mounts.clone();
    let monitor = VolumeMonitor::start_with(
        workspace.catalog(),
        source,
        None,
        MonitorOptions {
            poll: Duration::from_secs(3600),
            probe_deadline: Duration::from_millis(1500),
        },
    );
    monitor.refresh(RefreshReason::Mounted);
    loop {
        match monitor
            .next_event(Duration::from_secs(60))
            .expect("monitor event")
        {
            VolumeEvent::Volumes { came_online, .. } if came_online.contains(&volume) => break,
            _ => {}
        }
    }
    let bound = workspace
        .library()
        .volume(volume)
        .expect("volume")
        .expect("row");
    assert_eq!(bound.share_url.as_deref(), Some("smb://nas/archive"));

    let mut config = IndexConfig::new(workspace.catalog(), workspace.0.join("cache"))
        .with_volumes(monitor.handle());
    config.workers = 2;
    let mut service = IndexService::new(config);
    let generation = service.scan(&share.join("Archive"));
    loop {
        let event = service
            .next_event(Duration::from_secs(120))
            .expect("scan event");
        if let IndexEvent::Finished {
            generation: finished,
            outcome,
            message,
            ..
        } = event
        {
            assert_eq!(finished, generation);
            assert_eq!(outcome, ScanOutcome::Completed, "{message:?}");
            break;
        }
    }
    let library = workspace.library();
    let after = library
        .photos(
            &before
                .iter()
                .map(|photo| photo.id.clone())
                .collect::<Vec<_>>(),
        )
        .expect("photos");
    assert_eq!(after.len(), 3, "the same ids");
    for photo in &after {
        assert_eq!(photo.availability, Availability::Online);
        assert_eq!(photo.index_state, IndexState::Indexed, "{photo:?}");
        assert!(photo.fingerprint.is_some());
        let entry = photo.thumbnail.as_ref().expect("thumbnail");
        assert_eq!(entry.origin, PreviewOrigin::Embedded, "replaced");
        assert!(
            !library
                .lightroom_links(&photo.id)
                .expect("links")
                .is_empty()
        );
    }
    let picked = after
        .iter()
        .find(|photo| photo.file_name == "fujifilm-gfx-50r-iso100-compressed.raf")
        .expect("picked");
    assert_eq!(
        (picked.culling.flag, picked.culling.rating),
        (Flag::Picked, 3)
    );
    assert!(
        lightroom_thumbnails.iter().all(|path| !path.exists()),
        "Lightroom's thumbnails are removed when replaced"
    );
    assert!(library.lightroom_thumbnail_work().expect("work").is_empty());
}

#[test]
fn an_images_develop_settings_read_through_the_preset_mapping() {
    let folder = std::env::temp_dir().join(format!(
        "lysarkiv175-lightroom-develop-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("folder");
    let path = folder.join("Synthetic.lrcat");
    {
        let connection = rusqlite::Connection::open(&path).expect("catalog");
        connection
            .execute_batch(
                "CREATE TABLE Adobe_imageDevelopSettings (id_local INTEGER PRIMARY KEY, image INTEGER, text);
                 INSERT INTO Adobe_imageDevelopSettings VALUES (1, 7, 's = { Exposure2012 = 0.5, \
                 ToneCurvePV2012Red = { 0, 0, 128, 140, 255, 255 }, CropAngle = 0, \
                 WhiteBalance = \"Custom\", Temperature = 5100, Tint = 12 }');
                 INSERT INTO Adobe_imageDevelopSettings VALUES (2, 8, '');",
            )
            .expect("schema");
    }
    let conversion = lightroom_import::develop_settings(&path, 7)
        .expect("read")
        .expect("settings");
    let controls: Vec<(String, f32)> = conversion
        .preset
        .controls()
        .map(|(id, value)| (id.as_str().to_owned(), value))
        .collect();
    assert_eq!(
        controls,
        vec![
            ("white_balance.temperature".to_owned(), 5100.0),
            ("white_balance.tint".to_owned(), 12.0),
            ("light.exposure".to_owned(), 0.5),
        ]
    );
    let applied = conversion
        .preset
        .apply_to(&develop_settings::Adjustments::default());
    assert_eq!(applied.tone_curve.red[1], [128.0, 140.0]);
    assert_eq!(
        lightroom_import::develop_settings(&path, 8).expect("read"),
        None
    );
    assert_eq!(
        lightroom_import::develop_settings(&path, 9).expect("read"),
        None
    );
    let _ = std::fs::remove_dir_all(&folder);
}
