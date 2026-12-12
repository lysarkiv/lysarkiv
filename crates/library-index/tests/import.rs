//! An import (#305) catalogues only the files it is fed, logs them with the
//! import, indexes them, and proves nothing missing.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use catalog_sqlite::{
    Availability, IndexState, Library, PhotoFilter, PhotoImportMode, ScanOutcome,
};
use library_index::{IndexConfig, IndexEvent, IndexService, SyncChange};

const FIXTURES: [&str; 3] = [
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "pentax-k10d-iso100.pef",
];

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "library-index-import-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("card/DCIM/100CANON")).expect("workspace");
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
        for name in FIXTURES {
            fs::copy(
                fixtures.join(name),
                path.join("card/DCIM/100CANON").join(name),
            )
            .expect("fixture");
        }
        Self(path)
    }

    fn catalog(&self) -> PathBuf {
        self.0.join("catalog.sqlite3")
    }

    fn config(&self) -> IndexConfig {
        let mut config = IndexConfig::new(self.catalog(), self.0.join("cache"));
        config.workers = 2;
        config
    }

    /// The source folder, as given (not canonical: `/var` is a link on
    /// macOS, and the service rebases fed paths onto the resolved folder).
    fn card(&self) -> PathBuf {
        self.0.join("card")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_import_catalogues_only_what_it_is_fed_and_logs_it() {
    let workspace = Workspace::new("add");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let import = library
        .begin_import(PhotoImportMode::Add, &workspace.card(), None)
        .expect("begin");
    drop(library);

    let service = IndexService::new(workspace.config());
    let (feed, fed) = mpsc::channel();
    let _handle = service.import(import, &workspace.card(), fed);
    let folder = workspace.card().join("DCIM/100CANON");
    feed.send(vec![folder.join(FIXTURES[0])]).expect("feed");
    feed.send(vec![folder.join(FIXTURES[2]), folder.join("gone.raf")])
        .expect("feed");
    drop(feed);

    let mut started = false;
    let mut updated = 0;
    let finished = loop {
        let event = service
            .next_event(Duration::from_secs(120))
            .expect("import event");
        let IndexEvent::Import {
            import: event_import,
            change,
            ..
        } = event
        else {
            continue;
        };
        assert_eq!(event_import, import);
        match change {
            SyncChange::Started => started = true,
            SyncChange::Updated { photos, .. } => updated += photos.len(),
            SyncChange::Finished {
                outcome, progress, ..
            } => break (outcome, progress),
        }
    };
    assert!(started);
    assert!(updated >= 2);
    let (outcome, progress) = finished;
    assert_eq!(outcome, ScanOutcome::Completed);
    assert_eq!(progress.discovered, 2);
    assert_eq!(progress.indexed, 2);

    let library = Library::open(&workspace.catalog()).expect("open");
    let photos = library
        .import_photos(import, &PhotoFilter::default())
        .expect("photos");
    let mut names: Vec<_> = photos.iter().map(|photo| photo.file_name.clone()).collect();
    names.sort();
    assert_eq!(names, [FIXTURES[0], FIXTURES[2]]);
    assert!(photos.iter().all(|photo| {
        photo.index_state == IndexState::Indexed
            && photo.thumbnail.is_some()
            && photo
                .path
                .starts_with(fs::canonicalize(workspace.card()).unwrap())
    }));
    // The card's folder is catalogued; the unchecked photo is not, and
    // nothing became missing.
    let folders = library.catalogued_folders().expect("folders");
    assert_eq!(folders.len(), 1);
    assert_eq!(
        folders[0].root.path,
        fs::canonicalize(workspace.card()).unwrap()
    );
    assert_eq!(library.missing_count().expect("missing"), 0);
    let unchecked = fs::canonicalize(folder.join(FIXTURES[1])).unwrap();
    assert!(
        library
            .catalogued_paths(&[unchecked])
            .expect("paths")
            .is_empty()
    );
    assert_eq!(
        library.last_import().expect("last").expect("import").photos,
        2
    );
}

#[test]
fn an_import_proves_nothing_missing() {
    let workspace = Workspace::new("missing");
    let folder = workspace.card().join("DCIM/100CANON");
    let mut service = IndexService::new(workspace.config());
    // Catalogue the whole card, then delete one photo and import another
    // file: the deleted one is not marked missing by the import.
    service.scan(&workspace.card());
    loop {
        if let Some(IndexEvent::Finished { .. }) = service.next_event(Duration::from_secs(120)) {
            break;
        }
    }
    fs::remove_file(folder.join(FIXTURES[1])).expect("remove");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let import = library
        .begin_import(PhotoImportMode::Add, &workspace.card(), None)
        .expect("begin");
    let (feed, fed) = mpsc::channel();
    let handle = service.import(import, &workspace.card(), fed);
    feed.send(vec![folder.join(FIXTURES[0])]).expect("feed");
    // Stopping ends the import without closing the feed.
    handle.stop();
    loop {
        if let Some(IndexEvent::Import {
            change: SyncChange::Finished { outcome, .. },
            ..
        }) = service.next_event(Duration::from_secs(120))
        {
            assert_eq!(outcome, ScanOutcome::Completed);
            break;
        }
    }
    drop(feed);
    assert_eq!(library.missing_count().expect("missing"), 0);
    assert!(
        library
            .all_photos(&PhotoFilter::default())
            .expect("photos")
            .iter()
            .all(|photo| photo.availability == Availability::Online)
    );
}
