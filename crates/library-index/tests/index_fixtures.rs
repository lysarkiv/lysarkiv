//! End-to-end indexing of the committed RAW fixtures into a temporary
//! catalog and cache.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use catalog_sqlite::{
    Availability, EditCatalog, Flag, IndexState, Library, LibraryPhoto, PhotoFilter, PhotoId,
    PreviewOrigin, ScanOutcome,
};
#[path = "../../catalog-sqlite/tests/common/mod.rs"]
mod common;
use common::DOWNGRADE_TO_V6;
use develop_settings::{ControlId, DevelopSettings, EditDocument, EditHistory, control};
use library_index::{
    EncodedPreview, IndexConfig, IndexEvent, IndexService, ScanGeneration, ScanProgress,
    THUMBNAIL_LONG_EDGE, ThumbnailStore,
};

const FIXTURES: [&str; 3] = [
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "pentax-k10d-iso100.pef",
];

#[cfg(unix)]
#[test]
fn changing_permissions_does_not_reindex_a_raw() {
    use std::os::unix::fs::PermissionsExt;

    let name = FIXTURES[2];
    require_raw_fixtures!([name]);
    let workspace = Workspace::new("change-time");
    let root = workspace.root();
    fs::create_dir_all(&root).unwrap();
    let path = root.join(name);
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/raw")
            .join(name),
        &path,
    )
    .unwrap();
    let config = workspace.config();
    let mut service = IndexService::new(config.clone());
    let first = run_scan(&mut service, &root);
    let original = by_name(&first, name);
    assert_eq!(original.index_state, IndexState::Indexed);
    let before = original.identity.as_ref().unwrap();

    let mode = fs::metadata(&path).unwrap().permissions().mode();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode ^ 0o100)).unwrap();
    let changed = library_index::file_identity(&fs::metadata(&path).unwrap());
    assert_ne!(changed.change_token, before.change_token);
    assert_eq!(changed.modified_ns, before.modified_ns);
    assert_eq!(changed.byte_size, before.byte_size);

    let second = run_scan(&mut service, &root);
    assert_eq!(second.outcome, ScanOutcome::Completed);
    assert_eq!(second.progress.queued, 0);
    let updated = Library::open(&config.catalog_path)
        .unwrap()
        .photo(&original.id)
        .unwrap()
        .unwrap();
    assert_eq!(updated.index_state, IndexState::Indexed);
    assert_eq!(updated.identity, Some(changed));
    assert_eq!(updated.fingerprint, original.fingerprint);
    assert_eq!(updated.thumbnail, original.thumbnail);
}

#[test]
fn sidecar_changes_refresh_metadata_without_rebuilding_derivatives_or_culling() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("sidecar-refresh");
    workspace.populate();
    let root = workspace.root();
    let path = root.join(FIXTURES[0]);
    let sidecar = path.with_extension("xmp");
    let mut service = IndexService::new(workspace.config());
    let first = run_scan(&mut service, &root);
    let original = by_name(&first, FIXTURES[0]).clone();
    let mut library = Library::open(&workspace.config().catalog_path).expect("catalog");
    let packet = |title: &str| {
        format!(
            r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"
        xmlns:xmp="http://ns.adobe.com/xap/1.0/"
        xmlns:exif="http://ns.adobe.com/exif/1.0/"
        dc:title="{title}" xmp:Rating="5" xmp:Label="Red"
        exif:GPSLatitude="55,30N" exif:GPSLongitude="12,30E">
        <dc:subject><rdf:Bag><rdf:li>{title}</rdf:li></rdf:Bag></dc:subject>
        </rdf:Description></rdf:RDF>"#
        )
    };
    fs::write(&sidecar, packet("new sidecar")).unwrap();
    let second = run_scan(&mut service, &root);
    assert_eq!(second.progress.queued, 0, "sidecars never queue image work");
    let updated = by_name(&second, FIXTURES[0]);
    assert_eq!(updated.thumbnail, original.thumbnail);
    assert_eq!(updated.culling, original.culling, "never adopt on rescan");
    assert_eq!(updated.fingerprint, original.fingerprint);
    let details = library.photo_details(&original.id).unwrap().unwrap();
    assert_eq!(details.descriptive().title.as_deref(), Some("new sidecar"));
    assert_eq!(details.gps().unwrap().latitude, 55.5);
    assert_eq!(
        library
            .all_photos(&PhotoFilter {
                text: "new sidecar".into(),
                ..Default::default()
            })
            .unwrap()
            .len(),
        1
    );
    assert_eq!(updated.keywords.assigned.len(), 1);
    let before_size = fs::metadata(&sidecar).unwrap().len();
    fs::write(&sidecar, packet("new outside")).unwrap();
    assert_eq!(fs::metadata(&sidecar).unwrap().len(), before_size);
    fs::File::options()
        .write(true)
        .open(&sidecar)
        .unwrap()
        .set_times(
            fs::FileTimes::new()
                .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(2_000_000_000)),
        )
        .unwrap();
    run_scan(&mut service, &root);
    assert_eq!(
        library
            .photo_details(&original.id)
            .unwrap()
            .unwrap()
            .descriptive()
            .title
            .as_deref(),
        Some("new outside"),
        "mtime detects changes even when size is identical"
    );
    let mut edits = photo_metadata::DescriptiveEdits::default();
    edits.set_text(photo_metadata::EditField::Title, "catalog wins");
    library
        .set_descriptive_edits(&[(original.id.clone(), edits)])
        .unwrap();
    fs::write(&sidecar, packet("changed outside")).unwrap();
    let third = run_scan(&mut service, &root);
    assert_eq!(
        by_name(&third, FIXTURES[0])
            .effective_descriptive()
            .unwrap()
            .title
            .as_deref(),
        Some("catalog wins")
    );
    fs::write(&sidecar, b"malformed").unwrap();
    run_scan(&mut service, &root);
    let invalid = library.photo_details(&original.id).unwrap().unwrap();
    assert!(invalid.sidecar.is_none());
    assert!(!invalid.sidecar_stamps.is_empty());
    fs::remove_file(sidecar).unwrap();
    run_scan(&mut service, &root);
    let absent = library.photo_details(&original.id).unwrap().unwrap();
    assert!(absent.sidecar.is_none());
    assert!(library.sidecar_stamps(&original.id).unwrap().is_empty());
    assert_eq!(absent.gps(), absent.capture.gps);
}

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "library-index-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical"))
    }

    fn root(&self) -> PathBuf {
        self.0.join("photos")
    }

    fn config(&self) -> IndexConfig {
        let mut config = IndexConfig::new(self.0.join("catalog.sqlite3"), self.0.join("cache"));
        config.workers = 2;
        config
    }

    /// Copies (on APFS, clones) the fixtures into a library root: two at the
    /// top level, one in a subfolder, plus a corrupt RAW and a non-RAW file.
    fn populate(&self) {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
        let root = self.root();
        fs::create_dir_all(root.join("sub")).expect("folders");
        for (index, name) in FIXTURES.iter().enumerate() {
            let target = if index == 2 {
                root.join("sub").join(name)
            } else {
                root.join(name)
            };
            fs::copy(fixtures.join(name), target).expect("copy fixture");
        }
        fs::write(root.join("broken.pef"), b"not a raw file at all").expect("broken");
        fs::write(root.join("notes.txt"), b"ignored").expect("notes");
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ScanResult {
    generation: ScanGeneration,
    snapshot: Vec<LibraryPhoto>,
    photos: HashMap<PhotoId, LibraryPhoto>,
    outcome: ScanOutcome,
    progress: ScanProgress,
    message: Option<String>,
}

fn run_scan(service: &mut IndexService, root: &Path) -> ScanResult {
    let generation = service.scan(root);
    collect(service, generation)
}

fn collect(service: &IndexService, generation: ScanGeneration) -> ScanResult {
    let mut snapshot = None;
    let mut photos = HashMap::new();
    loop {
        let event = service
            .next_event(Duration::from_secs(120))
            .expect("scan event before timeout");
        assert_eq!(event.generation(), Some(generation));
        match event {
            IndexEvent::Snapshot {
                photos: rows, root, ..
            } => {
                assert!(snapshot.is_none(), "one snapshot per scan");
                assert_eq!(
                    root.path,
                    fs::canonicalize(&root.path).unwrap_or(root.path.clone())
                );
                for photo in &rows {
                    photos.insert(photo.id.clone(), photo.clone());
                }
                snapshot = Some(rows);
            }
            IndexEvent::Updated { photos: rows, .. } => {
                assert!(snapshot.is_some(), "the snapshot comes first");
                for photo in rows {
                    photos.insert(photo.id.clone(), photo);
                }
            }
            IndexEvent::Finished {
                outcome,
                progress,
                message,
                ..
            } => {
                return ScanResult {
                    generation,
                    snapshot: snapshot.unwrap_or_else(|| {
                        panic!("Finished({outcome:?}, {message:?}) without a snapshot")
                    }),
                    photos,
                    outcome,
                    progress,
                    message,
                };
            }
            IndexEvent::Background { .. }
            | IndexEvent::Added { .. }
            | IndexEvent::SyncIdle { .. }
            | IndexEvent::Import { .. } => {}
        }
    }
}

fn by_name<'a>(result: &'a ScanResult, name: &str) -> &'a LibraryPhoto {
    result
        .photos
        .values()
        .find(|photo| photo.file_name == name)
        .unwrap_or_else(|| panic!("{name} not found"))
}

fn tree_state(root: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut entries = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in fs::read_dir(directory).expect("read") {
            let entry = entry.expect("entry");
            let metadata = entry.metadata().expect("metadata");
            if metadata.is_dir() {
                stack.push(entry.path());
            }
            entries.push((
                entry.path(),
                metadata.len(),
                metadata.modified().expect("mtime"),
            ));
        }
    }
    entries.sort();
    entries
}

#[test]
fn indexing_fixtures_is_incremental_cancellable_and_leaves_originals_alone() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("fixtures");
    workspace.populate();
    let root = workspace.root();
    let before = tree_state(&root);
    let mut service = IndexService::new(workspace.config());
    let store = service.thumbnails();

    // Cold scan.
    let first = run_scan(&mut service, &root);
    assert_eq!(first.outcome, ScanOutcome::Completed, "{:?}", first.message);
    assert!(first.snapshot.is_empty());
    assert_eq!(first.photos.len(), 4, "the text file is not a photo");
    assert_eq!(first.progress.discovered, 4);
    assert_eq!(first.progress.queued, 4);
    assert_eq!(first.progress.indexed, 4);
    assert_eq!(first.progress.failed, 1);
    for name in FIXTURES {
        let photo = by_name(&first, name);
        assert_eq!(photo.index_state, IndexState::Indexed, "{name}");
        assert!(
            photo
                .fingerprint
                .as_deref()
                .unwrap()
                .starts_with("sha256-headtail-v1:")
        );
        let metadata = photo.metadata.as_ref().expect("metadata");
        assert!(
            metadata.make.is_some() && metadata.model.is_some(),
            "{name}"
        );
        assert!(
            metadata.capture_time.as_deref().unwrap().contains('T'),
            "{name}"
        );
        let thumbnail = photo.thumbnail.as_ref().expect("thumbnail");
        assert!(store.contains(thumbnail), "{name}");
        assert_eq!(thumbnail.width.max(thumbnail.height), THUMBNAIL_LONG_EDGE);
        let pixels = store.load(thumbnail).expect("decode thumbnail");
        assert_eq!(
            (pixels.width, pixels.height),
            (thumbnail.width, thumbnail.height)
        );
        assert_eq!(
            pixels.rgba8.len(),
            (pixels.width * pixels.height * 4) as usize
        );
        // The thumbnail has the displayed aspect of the original.
        let (width, height) = (metadata.width.unwrap(), metadata.height.unwrap());
        let swaps = matches!(metadata.orientation, 5..=8);
        let (display_width, display_height) = if swaps {
            (height, width)
        } else {
            (width, height)
        };
        assert_eq!(
            thumbnail.width > thumbnail.height,
            display_width > display_height,
            "{name}"
        );
    }
    let broken = by_name(&first, "broken.pef");
    // raw-loader classifies an unrecognizable container as unsupported.
    assert!(matches!(
        broken.index_state,
        IndexState::Unsupported | IndexState::Failed
    ));
    assert!(broken.index_message.is_some());
    assert!(broken.thumbnail.is_none());
    let mut paths: Vec<&PathBuf> = first.photos.values().map(|photo| &photo.path).collect();
    paths.sort();
    assert_eq!(paths.len(), 4);

    // Edits attach to the photo the scan found.
    let gfx = by_name(&first, FIXTURES[0]).clone();
    let mut edits = EditCatalog::open(&workspace.config().catalog_path).expect("edits");
    assert_eq!(edits.photo_for_source(&gfx.path).expect("photo"), gfx.id);
    let spec = control(ControlId::EXPOSURE.as_str()).expect("exposure");
    let mut document = EditDocument::new(DevelopSettings::default(), EditHistory::new(10));
    document.preview(spec, 0.7).expect("preview");
    assert!(document.commit_control(spec));
    edits.save(&gfx.id, &document).expect("save");

    // Warm rescan: everything comes from the catalog and the cache.
    let second = run_scan(&mut service, &root);
    assert_eq!(second.outcome, ScanOutcome::Completed);
    assert!(second.generation > first.generation);
    assert_eq!(second.snapshot.len(), 4);
    assert!(
        second
            .snapshot
            .iter()
            .filter(|photo| photo.index_state == IndexState::Indexed)
            .all(|photo| photo.thumbnail.is_some())
    );
    assert_eq!(second.progress.discovered, 4);
    assert_eq!(second.progress.queued, 0, "unchanged files are not re-read");
    assert!(by_name(&second, FIXTURES[0]).has_develop_state);

    // A deleted cache file is regenerated with the same key.
    let x_pro2 = by_name(&second, FIXTURES[1]).thumbnail.clone().unwrap();
    store.remove(&x_pro2.cache_key);
    let third = run_scan(&mut service, &root);
    assert_eq!(third.progress.queued, 1);
    assert_eq!(
        by_name(&third, FIXTURES[1]).thumbnail.as_ref(),
        Some(&x_pro2)
    );
    assert!(store.contains(&x_pro2));

    // Originals and their folders are untouched: same files, sizes, mtimes,
    // and no sidecars or caches beside them.
    assert_eq!(tree_state(&root), before);

    // A removed file is missing (its volume is here) but keeps its id,
    // metadata and edits.
    fs::remove_file(&gfx.path).expect("remove");
    let fourth = run_scan(&mut service, &root);
    let gone = &fourth.photos[&gfx.id];
    assert_eq!(gone.availability, Availability::Missing);
    assert!(gone.has_develop_state && gone.metadata.is_some());
    assert_eq!(fourth.progress.discovered, 3);
    let reloaded = edits.load(&gfx.id).expect("edits survive");
    assert_eq!(reloaded.committed(), document.committed());

    // A root folder gone from an online volume makes every photo under it
    // missing.
    let moved = workspace.0.join("moved-away");
    fs::rename(&root, &moved).expect("move away");
    let missing = run_scan(&mut service, &root);
    assert_eq!(missing.outcome, ScanOutcome::FolderMissing);
    assert!(
        missing
            .photos
            .values()
            .all(|photo| photo.availability == Availability::Missing)
    );
    fs::rename(&moved, &root).expect("move back");
    let back = run_scan(&mut service, &root);
    assert_eq!(back.outcome, ScanOutcome::Completed);
    assert_eq!(back.progress.queued, 0, "remounted files are not re-read");
    let library = Library::open(&workspace.config().catalog_path).expect("library");
    let online = library
        .photos_under(
            &root,
            &PhotoFilter {
                availability: Some(Availability::Online),
                ..PhotoFilter::default()
            },
        )
        .expect("online");
    assert_eq!(online.len(), 3);
}

#[test]
fn replaced_and_cancelled_scans_never_leak_events_and_converge() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("cancel");
    workspace.populate();
    let root = workspace.root();
    let mut service = IndexService::new(workspace.config());

    // Start a scan and immediately replace it: only the new scan's events
    // are delivered.
    let stale = service.scan(&root);
    let fresh = service.scan(&root);
    assert!(fresh > stale);
    let result = collect(&service, fresh);
    assert_eq!(result.generation, fresh);
    assert!(service.try_event().is_none());

    // Cancel a scan: it reports Cancelled (or Completed if it won the race)
    // and the next scan converges to the full library.
    let other = Workspace::new("cancel-second");
    other.populate();
    let generation = service.scan(&other.root());
    service.cancel();
    let cancelled = collect(&service, generation);
    assert!(matches!(
        cancelled.outcome,
        ScanOutcome::Cancelled | ScanOutcome::Completed
    ));
    let converged = run_scan(&mut service, &other.root());
    assert_eq!(converged.outcome, ScanOutcome::Completed);
    assert_eq!(
        converged
            .photos
            .values()
            .filter(|photo| photo.index_state == IndexState::Indexed)
            .count(),
        3
    );
    drop(service);
}

/// A catalog from before library v2 (#87) opens without touching originals,
/// keeps culling, edits and what it showed while its folder is away, and
/// re-reads the in-camera aspect in the background once the folder is back.
#[test]
fn a_library_v1_catalog_upgrades_in_the_background_and_tolerates_absent_folders() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("library-v1");
    workspace.populate();
    let root = workspace.root();
    let catalog = workspace.config().catalog_path;
    let mut service = IndexService::new(workspace.config());
    let first = run_scan(&mut service, &root);
    assert_eq!(first.outcome, ScanOutcome::Completed, "{:?}", first.message);
    let gfx = by_name(&first, FIXTURES[0]).clone();
    let x_pro2 = by_name(&first, FIXTURES[1]).clone();
    assert_eq!(
        gfx.metadata.as_ref().unwrap().in_camera_aspect,
        Some((4, 3))
    );

    let mut library = Library::open(&catalog).expect("library");
    library
        .set_flag(std::slice::from_ref(&gfx.id), Flag::Picked)
        .expect("pick");
    library
        .set_rating(std::slice::from_ref(&x_pro2.id), 3)
        .expect("rate");
    drop(library);
    let mut edits = EditCatalog::open(&catalog).expect("edits");
    let spec = control(ControlId::EXPOSURE.as_str()).expect("exposure");
    let mut document = EditDocument::new(DevelopSettings::default(), EditHistory::new(10));
    document.preview(spec, 0.7).expect("preview");
    assert!(document.commit_control(spec));
    edits.save(&gfx.id, &document).expect("save");
    drop(edits);
    let culled = Library::open(&catalog)
        .expect("library")
        .photos_under(&root, &PhotoFilter::default())
        .expect("photos");

    // Back to a v1 catalog written by extractor 1, with the folder away.
    rusqlite::Connection::open(&catalog)
        .expect("raw")
        .execute_batch(&format!(
            "{DOWNGRADE_TO_V6}
             DROP TABLE lightroom_links;
             DROP TABLE lightroom_imports;
             DROP TABLE photo_descriptive_edits;
             ALTER TABLE photo_metadata DROP COLUMN descriptive_json;
             ALTER TABLE photo_metadata DROP COLUMN details_json;
             ALTER TABLE photo_metadata DROP COLUMN aspect_width;
             ALTER TABLE photo_metadata DROP COLUMN aspect_height;
             UPDATE photo_metadata SET extractor_version = 1;
             UPDATE catalog_components SET version = 1 WHERE component = 'library';"
        ))
        .expect("downgrade");
    let moved = workspace.0.join("unmounted");
    fs::rename(&root, &moved).expect("unmount");

    // On the startup disk an absent folder is missing, never dropped.
    let offline = run_scan(&mut service, &root);
    assert_eq!(offline.outcome, ScanOutcome::FolderMissing);
    assert_eq!(offline.progress.queued, 0);
    for before in &culled {
        let after = &offline.photos[&before.id];
        assert_eq!(after.availability, Availability::Missing);
        assert_eq!(
            after.index_state, before.index_state,
            "{}",
            before.file_name
        );
        assert_eq!(after.culling, before.culling, "{}", before.file_name);
        assert_eq!(after.has_develop_state, before.has_develop_state);
        assert_eq!(after.thumbnail, before.thumbnail, "{}", before.file_name);
        assert_eq!(
            after
                .metadata
                .as_ref()
                .map(|metadata| metadata.model.clone()),
            before
                .metadata
                .as_ref()
                .map(|metadata| metadata.model.clone())
        );
    }
    assert_eq!(
        offline.photos[&gfx.id]
            .metadata
            .as_ref()
            .unwrap()
            .in_camera_aspect,
        None,
        "not read yet"
    );

    // Remounted: the photos with old metadata are re-read, and so is the
    // file an older decoder refused; nothing else is.
    fs::rename(&moved, &root).expect("remount");
    let back = run_scan(&mut service, &root);
    assert_eq!(back.outcome, ScanOutcome::Completed, "{:?}", back.message);
    let refused = culled
        .iter()
        .filter(|photo| photo.index_state == IndexState::Unsupported)
        .count();
    assert_eq!(back.progress.queued, (FIXTURES.len() + refused) as u64);
    for before in &culled {
        let snapshot = back
            .snapshot
            .iter()
            .find(|photo| photo.id == before.id)
            .expect("snapshot row");
        assert_eq!(snapshot.index_state, before.index_state, "stays indexed");
        let after = &back.photos[&before.id];
        assert_eq!(after.availability, Availability::Online);
        assert_eq!(
            after.index_state, before.index_state,
            "{}",
            before.file_name
        );
        assert_eq!(after.culling, before.culling, "{}", before.file_name);
        assert_eq!(after.thumbnail, before.thumbnail, "{}", before.file_name);
        assert_eq!(after.metadata, before.metadata, "{}", before.file_name);
    }
    assert_eq!(
        back.photos[&x_pro2.id]
            .metadata
            .as_ref()
            .unwrap()
            .in_camera_aspect,
        Some((3, 2))
    );
    let library = Library::open(&catalog).expect("library");
    let details = library
        .photo_details(&gfx.id)
        .expect("details")
        .expect("re-read details");
    assert_eq!(details.camera.serial_number.as_deref(), Some("84055959"));
    assert!(details.fujifilm.is_some());
    drop(library);
    let edits = EditCatalog::open(&catalog).expect("edits");
    assert_eq!(
        edits.load(&gfx.id).expect("edits").committed(),
        document.committed()
    );
    assert_eq!(run_scan(&mut service, &root).progress.queued, 0, "once");
}

/// An extractor that reads a photo's orientation differently (a CRW's
/// CIFF rotation, #275) leaves its offline preview sideways under the same
/// key: the re-read discards it, and keeps the others.
#[test]
fn a_re_read_that_turns_a_photo_discards_its_offline_preview() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("reoriented");
    workspace.populate();
    let root = workspace.root();
    let config = workspace.config();
    let catalog = config.catalog_path.clone();
    let store = config.thumbnails();
    let mut service = IndexService::new(workspace.config());
    let first = run_scan(&mut service, &root);
    assert_eq!(first.outcome, ScanOutcome::Completed, "{:?}", first.message);
    let turned = by_name(&first, FIXTURES[2]).clone();
    let kept = by_name(&first, FIXTURES[1]).clone();
    assert_eq!(turned.metadata.as_ref().unwrap().orientation, 1);

    let mut library = Library::open(&catalog).expect("library");
    let mut keys = Vec::new();
    for photo in [&turned, &kept] {
        let fingerprint = photo.fingerprint.clone().expect("fingerprint");
        let key = ThumbnailStore::preview_key(&photo.id, &fingerprint);
        let encoded = EncodedPreview {
            width: 1,
            height: 1,
            jpeg: b"sideways".to_vec(),
        };
        let entry = store
            .write_preview(&key, &encoded, PreviewOrigin::Embedded, &fingerprint, None)
            .expect("preview");
        library
            .record_preview(&photo.id, &entry, false)
            .expect("record");
        keys.push(key);
    }
    drop(library);
    // As an older extractor left them: one photo with another orientation.
    let connection = rusqlite::Connection::open(&catalog).expect("raw");
    connection
        .execute_batch("UPDATE photo_metadata SET extractor_version = 1")
        .expect("older extractor");
    connection
        .execute(
            "UPDATE photo_metadata SET orientation = 6 WHERE photo_id = ?1",
            [turned.id.as_str()],
        )
        .expect("turned");
    drop(connection);

    let back = run_scan(&mut service, &root);
    assert_eq!(back.outcome, ScanOutcome::Completed, "{:?}", back.message);
    assert_eq!(back.progress.queued, FIXTURES.len() as u64);
    assert_eq!(
        back.photos[&turned.id]
            .metadata
            .as_ref()
            .unwrap()
            .orientation,
        1
    );
    let library = Library::open(&catalog).expect("library");
    assert_eq!(library.stored_preview(&turned.id).expect("read"), None);
    assert!(!store.preview_path(&keys[0]).exists(), "file removed");
    assert_eq!(
        library
            .stored_preview(&kept.id)
            .expect("read")
            .map(|preview| preview.entry.cache_key),
        Some(keys[1].clone())
    );
    assert!(store.preview_path(&keys[1]).is_file(), "file kept");
}

/// The shared metadata bump (#191) refreshes every format, once.
#[test]
fn a_shared_metadata_extractor_bump_refreshes_every_format_once() {
    require_raw_fixtures!([
        "canon-eos-10d.crw",
        "canon-eos-5d-iso400.cr2",
        "nikon-z-50-iso250-12bit-lossless.nef"
    ]);
    const CRW: &str = "canon-eos-10d.crw";
    let workspace = Workspace::new("crw-refresh");
    let root = workspace.root();
    fs::create_dir_all(&root).expect("root");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    for name in [
        CRW,
        "canon-eos-5d-iso400.cr2",
        "nikon-z-50-iso250-12bit-lossless.nef",
    ] {
        fs::copy(fixtures.join(name), root.join(name)).expect("copy fixture");
    }
    let config = workspace.config();
    let catalog = config.catalog_path.clone();
    let mut service = IndexService::new(config);
    let first = run_scan(&mut service, &root);
    assert_eq!(first.outcome, ScanOutcome::Completed, "{:?}", first.message);
    assert_eq!(first.progress.queued, 3);

    rusqlite::Connection::open(&catalog)
        .expect("raw")
        .execute_batch("UPDATE photo_metadata SET extractor_version = 5")
        .expect("older extractor");
    let back = run_scan(&mut service, &root);
    assert_eq!(back.outcome, ScanOutcome::Completed, "{:?}", back.message);
    assert_eq!(
        back.progress.queued, 3,
        "all formats gain XMP GPS and stamps"
    );
    assert_eq!(
        by_name(&back, CRW).metadata.as_ref().unwrap().iso,
        Some(200)
    );
    assert_eq!(run_scan(&mut service, &root).progress.queued, 0);
}

/// A file the decoder refuses keeps its embedded preview as its thumbnail
/// (#282); a file with nothing readable has none.
#[test]
fn an_unsupported_photo_keeps_its_embedded_preview() {
    let workspace = Workspace::new("unsupported-preview");
    let root = workspace.root();
    fs::create_dir_all(&root).expect("root");
    let scan = raw_loader::samples::film_scan_nef("Nikon", "Nikon SUPER COOLSCAN 5000 ED", 60, 40);
    fs::write(root.join("ROLL1_1.nef"), scan).expect("scan");
    fs::write(root.join("blank.nef"), b"II*\0 nothing more").expect("blank");
    let config = workspace.config();
    let cache = config.cache_dir.clone();
    let mut service = IndexService::new(config);
    let first = run_scan(&mut service, &root);
    assert_eq!(first.outcome, ScanOutcome::Completed, "{:?}", first.message);

    let scan = by_name(&first, "ROLL1_1.nef");
    assert_eq!(scan.index_state, IndexState::Unsupported);
    assert!(
        scan.index_message
            .as_deref()
            .is_some_and(|message| message.contains("film scan")),
        "{:?}",
        scan.index_message
    );
    let thumbnail = scan.thumbnail.as_ref().expect("the scan's picture");
    assert_eq!((thumbnail.width, thumbnail.height), (60, 40));
    let store = ThumbnailStore::new(&cache);
    assert!(store.entry_path(thumbnail).is_file());

    let blank = by_name(&first, "blank.nef");
    assert_ne!(blank.index_state, IndexState::Indexed);
    assert!(blank.thumbnail.is_none());

    // Scanned again, unchanged: nothing is read again.
    let again = run_scan(&mut service, &root);
    assert_eq!(again.progress.queued, 0);
    assert_eq!(
        again.photos[&scan.id]
            .thumbnail
            .as_ref()
            .map(|entry| &entry.cache_key),
        Some(&thumbnail.cache_key)
    );
}

/// A photo an older decoder refused is read again once the decoder's
/// support grows (#279), and only once.
#[test]
fn an_unsupported_photo_is_retried_once_when_support_grows() {
    require_raw_fixtures!(["apple-iphone-16-pro-max-proraw.dng"]);
    const PRORAW: &str = "apple-iphone-16-pro-max-proraw.dng";
    let workspace = Workspace::new("support");
    let root = workspace.root();
    fs::create_dir_all(&root).expect("root");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    fs::copy(fixtures.join(PRORAW), root.join(PRORAW)).expect("copy fixture");
    let config = workspace.config();
    let catalog = config.catalog_path.clone();
    let mut service = IndexService::new(config);
    let first = run_scan(&mut service, &root);
    assert_eq!(first.outcome, ScanOutcome::Completed, "{:?}", first.message);
    let photo = by_name(&first, PRORAW).clone();
    assert_eq!(photo.index_state, IndexState::Indexed);

    let refuse = |indexed_unix_ms: i64| {
        let connection = rusqlite::Connection::open(&catalog).expect("raw");
        connection
            .execute(
                "UPDATE photos SET index_state = 'unsupported',
                     index_message = 'LinearRaw is not supported', indexed_unix_ms = ?2
                 WHERE id = ?1",
                rusqlite::params![photo.id.as_str(), indexed_unix_ms],
            )
            .expect("unsupported");
        connection
            .execute(
                "DELETE FROM photo_metadata WHERE photo_id = ?1",
                [photo.id.as_str()],
            )
            .expect("no metadata");
        connection
    };

    // As a catalog an older app left: refused, and no support version yet.
    refuse(1)
        .execute(
            "DELETE FROM library_settings WHERE key = 'index.support_version'",
            [],
        )
        .expect("older app");
    let retried = run_scan(&mut service, &root);
    assert_eq!(retried.outcome, ScanOutcome::Completed);
    assert_eq!(retried.progress.queued, 1);
    let after = &retried.photos[&photo.id];
    assert_eq!(after.index_state, IndexState::Indexed);
    assert_eq!(after.metadata.as_ref().unwrap().width, Some(4032));

    // Refused again after this version's epoch: not read again.
    let epoch = Library::open(&catalog)
        .expect("library")
        .support_epoch(library_index::SUPPORT_VERSION)
        .expect("epoch");
    drop(refuse(epoch + 1));
    let settled = run_scan(&mut service, &root);
    assert_eq!(settled.outcome, ScanOutcome::Completed);
    assert_eq!(settled.progress.queued, 0);
    assert_eq!(
        settled.photos[&photo.id].index_state,
        IndexState::Unsupported
    );
}

/// An existing `.xmp` sidecar is read into the details and never changed;
/// none is created for photos without one.
#[test]
fn an_existing_sidecar_is_read_and_left_alone() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("sidecar");
    workspace.populate();
    let root = workspace.root();
    let sidecar = root.join("fujifilm-x-pro2-iso500-compressed.xmp");
    let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF
 xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"
  xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4">
  <dc:subject><rdf:Bag><rdf:li>Lisbon</rdf:li><rdf:li>Street</rdf:li></rdf:Bag></dc:subject>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#;
    fs::write(&sidecar, packet).expect("sidecar");
    let before = tree_state(&root);
    let mut service = IndexService::new(workspace.config());
    let scan = run_scan(&mut service, &root);
    assert_eq!(scan.outcome, ScanOutcome::Completed, "{:?}", scan.message);
    assert_eq!(tree_state(&root), before, "nothing written next to photos");
    assert_eq!(fs::read_to_string(&sidecar).expect("read"), packet);

    let library = Library::open(&workspace.config().catalog_path).expect("library");
    let x_pro2 = by_name(&scan, FIXTURES[1]);
    let details = library
        .photo_details(&x_pro2.id)
        .expect("details")
        .expect("indexed details");
    let read = details.sidecar.as_ref().expect("sidecar read");
    assert_eq!(read.file_name, "fujifilm-x-pro2-iso500-compressed.xmp");
    assert_eq!(read.descriptive.keywords, ["Lisbon", "Street"]);
    assert_eq!(read.descriptive.rating, Some(4));
    assert_eq!(
        details.descriptive().creators,
        ["FRANCISCO CRIBARI"],
        "embedded fields fill what the sidecar lacks"
    );
    let gfx = by_name(&scan, FIXTURES[0]);
    let gfx = library
        .photo_details(&gfx.id)
        .expect("details")
        .expect("gfx");
    assert!(gfx.sidecar.is_none());
}
