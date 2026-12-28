//! Scans of folders inside catalogued folders, Add Folder to Catalog and
//! background synchronisation (#227, step 2), on the committed fixtures.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use catalog_sqlite::{Availability, IndexState, Library, PhotoFilter, ScanOutcome, SourceFile};
use library_index::{IndexConfig, IndexEvent, IndexService, SyncChange};

const FIXTURES: [&str; 3] = [
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "pentax-k10d-iso100.pef",
];
const WAIT: Duration = Duration::from_secs(120);

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "library-folders-{name}-{}-{}",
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

    fn library(&self) -> Library {
        Library::open(&self.0.join("catalog.sqlite3")).expect("catalog")
    }

    /// `2024/Rome` holds two fixtures, `2024/Oslo` one.
    fn populate(&self) {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
        let root = self.root();
        for (index, name) in FIXTURES.iter().enumerate() {
            let folder = root.join(if index < 2 { "2024/Rome" } else { "2024/Oslo" });
            fs::create_dir_all(&folder).expect("folder");
            fs::copy(fixtures.join(name), folder.join(name)).expect("copy fixture");
        }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs a foreground scan to its end: the snapshot's folder and photo
/// count, and the outcome.
fn scan(service: &mut IndexService, folder: &Path) -> (PathBuf, usize, ScanOutcome) {
    let generation = service.scan(folder);
    let mut snapshot = None;
    loop {
        let event = service.next_event(WAIT).expect("scan event");
        match event {
            IndexEvent::Snapshot {
                generation: of,
                folder,
                photos,
                ..
            } if of == generation => snapshot = Some((folder, photos.len())),
            IndexEvent::Finished {
                generation: of,
                outcome,
                ..
            } if of == generation => {
                let (folder, count) = snapshot.expect("snapshot first");
                return (folder, count, outcome);
            }
            _ => {}
        }
    }
}

#[test]
fn a_folder_inside_a_catalogued_folder_is_scanned_as_itself() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("inside");
    workspace.populate();
    let mut service = IndexService::new(workspace.config());
    let (folder, _, outcome) = scan(&mut service, &workspace.root());
    assert_eq!(folder, workspace.root());
    assert_eq!(outcome, ScanOutcome::Completed);

    // Rome is shown: its two photos, no new catalogued folder.
    let rome = workspace.root().join("2024/Rome");
    let (folder, count, outcome) = scan(&mut service, &rome);
    assert_eq!(
        (folder, count, outcome),
        (rome.clone(), 2, ScanOutcome::Completed)
    );
    let library = workspace.library();
    assert_eq!(library.catalogued_folders().expect("folders").len(), 1);

    // A photo deleted from Oslo is not noticed by a scan of Rome.
    let oslo = workspace.root().join("2024/Oslo").join(FIXTURES[2]);
    fs::remove_file(&oslo).expect("delete");
    scan(&mut service, &rome);
    let photos = library.all_photos(&PhotoFilter::default()).expect("photos");
    let deleted = photos
        .iter()
        .find(|photo| photo.path == oslo)
        .expect("Oslo's photo");
    assert_eq!(deleted.availability, Availability::Online);
    // Scanning Oslo does.
    scan(&mut service, &workspace.root().join("2024/Oslo"));
    let deleted = library.photo(&deleted.id).expect("query").expect("photo");
    assert_eq!(deleted.availability, Availability::Missing);
}

/// From the moment a folder is added until its walk ends, the
/// synchroniser is not idle: the catalog has the folder before its walk is
/// queued, and nothing may look done in between.
#[test]
fn an_added_folder_is_busy_until_its_walk_ends() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("adding");
    workspace.populate();
    let service = IndexService::new(workspace.config());
    service.add_folder(&workspace.root());
    assert!(service.adding() || !service.syncing().is_empty());
    assert!(service.wait_synced(WAIT));
    assert!(!service.adding());
    let photos = workspace
        .library()
        .all_photos(&PhotoFilter::default())
        .expect("photos");
    assert_eq!(photos.len(), 3);
    assert!(
        photos
            .iter()
            .all(|photo| photo.index_state == IndexState::Indexed)
    );
}

#[test]
fn added_folders_synchronise_in_the_background_after_the_foreground() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("sync");
    workspace.populate();
    let service = IndexService::new(workspace.config());
    service.add_folder(&workspace.root());
    let mut added = None;
    let mut started = HashSet::new();
    let mut finished = None;
    while finished.is_none() {
        match service.next_event(WAIT).expect("event") {
            IndexEvent::Added { result, .. } => added = Some(result.expect("added")),
            IndexEvent::Background {
                generation,
                folder,
                change,
                ..
            } => match change {
                SyncChange::Started => {
                    assert_eq!(folder, workspace.root());
                    started.insert(generation);
                }
                SyncChange::Updated { .. } => assert!(started.contains(&generation)),
                SyncChange::Finished { outcome, .. } => finished = Some(outcome),
            },
            other => panic!("only background events: {other:?}"),
        }
    }
    assert_eq!(finished, Some(ScanOutcome::Completed));
    let root = added.expect("Added before the walk");
    assert_eq!(root.path, workspace.root());
    assert!(service.wait_synced(WAIT));
    assert!(service.syncing().is_empty());
    let library = workspace.library();
    let photos = library.all_photos(&PhotoFilter::default()).expect("photos");
    assert_eq!(photos.len(), 3);
    assert!(
        photos
            .iter()
            .all(|photo| photo.index_state == IndexState::Indexed)
    );

    // A synchronisation asked for while the person's scan runs waits for
    // it, and has nothing left to do once that scan covered its folder.
    let mut service = service;
    let generation = service.scan(&workspace.root());
    service.sync(root.volume, None);
    let mut foreground_done = false;
    loop {
        match service.next_event(WAIT) {
            Some(IndexEvent::Finished { generation: of, .. }) if of == generation => {
                foreground_done = true;
            }
            Some(IndexEvent::Background { .. }) => {
                panic!("the background walk waits, then finds it covered")
            }
            Some(_) => {}
            None => break,
        }
        if foreground_done && service.wait_synced(WAIT) {
            break;
        }
    }
    assert!(foreground_done);
    while let Some(event) = service.next_event(Duration::from_millis(200)) {
        assert!(
            !matches!(event, IndexEvent::Background { .. }),
            "nothing walked: {event:?}"
        );
    }

    // Asked for afterwards, it walks.
    service.sync(root.volume, Some(workspace.root().join("2024/Rome")));
    let mut walked = false;
    while !walked {
        if let IndexEvent::Background {
            folder,
            change: SyncChange::Finished { outcome, .. },
            ..
        } = service.next_event(WAIT).expect("event")
        {
            assert_eq!(folder, workspace.root().join("2024/Rome"));
            assert_eq!(outcome, ScanOutcome::Completed);
            walked = true;
        }
    }
}

#[test]
fn a_folder_that_holds_catalogued_folders_becomes_their_parent() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("parent");
    workspace.populate();
    let mut service = IndexService::new(workspace.config());
    let rome = workspace.root().join("2024/Rome");
    scan(&mut service, &rome);
    let (folder, count, _) = scan(&mut service, &workspace.root());
    assert_eq!((folder, count), (workspace.root(), 2));
    let library = workspace.library();
    let folders = library.catalogued_folders().expect("folders");
    assert_eq!(folders.len(), 2);
    let outermost = library
        .outermost_roots(folders[0].root.volume)
        .expect("outermost");
    assert_eq!(outermost.len(), 1);
    assert_eq!(outermost[0].root.path, workspace.root());
    assert_eq!(
        library
            .all_photos(&PhotoFilter::default())
            .expect("photos")
            .len(),
        3,
        "Rome's photos are kept, not duplicated"
    );
}

/// Runs a check (#399) to its end: its progress and outcome, and whether it
/// delivered a snapshot.
fn check(service: &mut IndexService, folder: &Path) -> (bool, u64, ScanOutcome) {
    let generation = service.check(folder);
    let mut snapshot = false;
    loop {
        match service.next_event(WAIT).expect("check event") {
            IndexEvent::Snapshot { generation: of, .. } if of == generation => snapshot = true,
            IndexEvent::Finished {
                generation: of,
                outcome,
                progress,
                ..
            } if of == generation => return (snapshot, progress.uncatalogued, outcome),
            _ => {}
        }
    }
}

#[test]
fn a_check_counts_new_photos_and_notices_missing_ones_without_adding() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("check");
    workspace.populate();
    let mut service = IndexService::new(workspace.config());
    let rome = workspace.root().join("2024/Rome");
    scan(&mut service, &rome);
    let library = workspace.library();
    let all = |library: &Library| library.all_photos(&PhotoFilter::default()).expect("photos");
    assert_eq!(all(&library).len(), 2);

    // A parent that is not catalogued is not filed by a check.
    let (snapshot, _, outcome) = check(&mut service, &workspace.root());
    assert_eq!((snapshot, outcome), (false, ScanOutcome::Completed));
    assert_eq!(library.catalogued_folders().expect("folders").len(), 1);
    assert_eq!(all(&library).len(), 2);

    // A new photo in Rome is counted, not added; a deleted one is missing.
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    fs::copy(fixtures.join(FIXTURES[2]), rome.join("new.pef")).expect("copy");
    let gone = rome.join(FIXTURES[0]);
    fs::remove_file(&gone).expect("delete");
    let (snapshot, uncatalogued, outcome) = check(&mut service, &rome);
    assert_eq!(
        (snapshot, uncatalogued, outcome),
        (true, 1, ScanOutcome::Completed)
    );
    let photos = all(&library);
    assert_eq!(photos.len(), 2, "nothing added");
    let missing = photos
        .iter()
        .find(|photo| photo.path == gone)
        .expect("gone");
    assert_eq!(missing.availability, Availability::Missing);

    // A background check adds nothing either; a sync does.
    let volume = library.catalogued_folders().expect("folders")[0]
        .root
        .volume;
    service.check_in_background(volume, Some(rome.clone()));
    assert!(service.wait_synced(WAIT));
    assert_eq!(all(&library).len(), 2);
    service.sync(volume, Some(rome.clone()));
    assert!(service.wait_synced(WAIT));
    assert_eq!(all(&library).len(), 3);
}

#[test]
fn a_check_proposes_a_move_but_adds_no_new_photo() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("check-move");
    workspace.populate();
    let mut service = IndexService::new(workspace.config());
    let rome = workspace.root().join("2024/Rome");
    scan(&mut service, &rome);
    let library = workspace.library();
    let all = |library: &Library| library.all_photos(&PhotoFilter::default()).expect("photos");
    let moved = all(&library)
        .into_iter()
        .find(|photo| photo.path == rome.join(FIXTURES[0]))
        .expect("catalogued");

    // One photo moves into a new subfolder; an unrelated one is new.
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    fs::create_dir_all(rome.join("Day 1")).expect("folder");
    fs::rename(rome.join(FIXTURES[0]), rome.join("Day 1").join(FIXTURES[0])).expect("move");
    fs::copy(fixtures.join(FIXTURES[2]), rome.join("new.pef")).expect("copy");

    let (_, uncatalogued, outcome) = check(&mut service, &rome);
    assert_eq!((uncatalogued, outcome), (1, ScanOutcome::Completed));
    assert!(
        all(&library)
            .iter()
            .all(|photo| photo.path != rome.join("new.pef")),
        "the new photo is not added"
    );
    let proposals = library.move_proposals().expect("proposals");
    assert_eq!(proposals.len(), 1, "{proposals:?}");
    assert_eq!(proposals[0].photos, vec![moved.id]);
    assert_eq!(proposals[0].to, rome.join("Day 1"));
}

/// A copy of `from` at `to` with the same size but other content: one
/// byte near the start flipped, so the head-and-tail fingerprint differs.
fn altered_copy(from: &Path, to: &Path) {
    let mut bytes = fs::read(from).expect("read");
    bytes[1000] ^= 0xff;
    fs::create_dir_all(to.parent().expect("parent")).expect("folder");
    fs::write(to, bytes).expect("write");
}

#[test]
fn a_check_leaves_a_different_photo_with_a_missing_ones_name_and_size_out() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("check-lookalike");
    workspace.populate();
    let mut service = IndexService::new(workspace.config());
    let rome = workspace.root().join("2024/Rome");
    scan(&mut service, &rome);
    let library = workspace.library();

    // The photo is gone; another file with its name and size turns up.
    let original = rome.join(FIXTURES[0]);
    let lookalike = rome.join("Other").join(FIXTURES[0]);
    altered_copy(&original, &lookalike);
    fs::remove_file(&original).expect("delete");

    let (_, uncatalogued, outcome) = check(&mut service, &rome);
    assert_eq!((uncatalogued, outcome), (1, ScanOutcome::Completed));
    let photos = library.all_photos(&PhotoFilter::default()).expect("photos");
    assert_eq!(photos.len(), 2, "nothing added");
    assert!(photos.iter().all(|photo| photo.path != lookalike));
    assert!(library.move_proposals().expect("proposals").is_empty());
}

#[test]
fn a_check_catalogues_only_one_true_match_for_a_moved_photo() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("check-copies");
    workspace.populate();
    let mut service = IndexService::new(workspace.config());
    let rome = workspace.root().join("2024/Rome");
    scan(&mut service, &rome);
    let library = workspace.library();
    let original = rome.join(FIXTURES[0]);
    let id = library
        .all_photos(&PhotoFilter::default())
        .expect("photos")
        .into_iter()
        .find(|photo| photo.path == original)
        .expect("catalogued")
        .id;

    // Moved to A, with an identical backup in B and a lookalike in C.
    let (a, b, c) = (
        rome.join("A").join(FIXTURES[0]),
        rome.join("B").join(FIXTURES[0]),
        rome.join("C").join(FIXTURES[0]),
    );
    altered_copy(&original, &c);
    fs::create_dir_all(b.parent().expect("parent")).expect("folder");
    fs::copy(&original, &b).expect("backup");
    fs::create_dir_all(a.parent().expect("parent")).expect("folder");
    fs::rename(&original, &a).expect("move");

    // Checked twice: the second check must not claim the backup either.
    for _ in 0..2 {
        let (_, uncatalogued, outcome) = check(&mut service, &rome);
        assert_eq!((uncatalogued, outcome), (2, ScanOutcome::Completed));
        let catalogued: Vec<PathBuf> = library
            .all_photos(&PhotoFilter::default())
            .expect("photos")
            .into_iter()
            .map(|photo| photo.path)
            .filter(|path| [&a, &b, &c].contains(&path))
            .collect();
        assert_eq!(catalogued, vec![a.clone()]);
        let proposals = library.move_proposals().expect("proposals");
        assert_eq!(proposals.len(), 1, "{proposals:?}");
        assert_eq!(proposals[0].photos, vec![id.clone()]);
        assert_eq!(proposals[0].to, rome.join("A"));
    }
}

#[test]
fn an_unrelated_photo_with_the_same_name_and_size_does_not_block_a_move() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("check-unrelated");
    workspace.populate();
    let mut service = IndexService::new(workspace.config());
    let rome = workspace.root().join("2024/Rome");
    let original = rome.join(FIXTURES[0]);
    scan(&mut service, &rome);
    let mut library = workspace.library();
    let id = library
        .all_photos(&PhotoFilter::default())
        .expect("photos")
        .into_iter()
        .find(|photo| photo.path == original)
        .expect("catalogued")
        .id;

    // Another photo with the same name and size is catalogued but not
    // indexed yet (no fingerprint), as one registered by a scan still
    // running would be.
    let lookalike = rome.join("Other").join(FIXTURES[0]);
    altered_copy(&original, &lookalike);
    let root = library.catalogued_folders().expect("folders")[0].root.id;
    let registering = library.begin_scan(root).expect("scan");
    let metadata = fs::metadata(&lookalike).expect("metadata");
    library
        .register(
            registering,
            &[SourceFile {
                path: lookalike.clone(),
                identity: library_index::file_identity(&metadata),
            }],
        )
        .expect("register");
    library
        .finish_scan(registering, ScanOutcome::Cancelled)
        .expect("finish");

    // The photo moves; the lookalike does not stop the move being found.
    let moved = rome.join("Day 1").join(FIXTURES[0]);
    fs::create_dir_all(moved.parent().expect("parent")).expect("folder");
    fs::rename(&original, &moved).expect("move");
    let (_, uncatalogued, outcome) = check(&mut service, &rome);
    assert_eq!((uncatalogued, outcome), (0, ScanOutcome::Completed));
    let proposals = library.move_proposals().expect("proposals");
    assert_eq!(proposals.len(), 1, "{proposals:?}");
    assert_eq!(proposals[0].photos, vec![id]);
    assert_eq!(proposals[0].to, rome.join("Day 1"));
}
