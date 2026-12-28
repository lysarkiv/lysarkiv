//! An import (#305) catalogues only the files it is fed, logs them with the
//! import, indexes them, and proves nothing missing.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use catalog_sqlite::{
    Availability, ImportChoice, IndexState, Library, PhotoFilter, PhotoImportMode, ScanOutcome,
};
use library_index::{IndexConfig, IndexEvent, IndexService, SyncChange};

const FIXTURES: [&str; 3] = [
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "pentax-k10d-iso100.pef",
];

#[test]
fn import_adopts_sidecar_culling_only_when_enabled() {
    require_raw_fixtures!(FIXTURES);
    for adopt in [false, true] {
        let workspace = Workspace::new(if adopt {
            "adopt-culling"
        } else {
            "ignore-culling"
        });
        let source = workspace.card().join("DCIM/100CANON").join(FIXTURES[0]);
        fs::write(
            source.with_extension("xmp"),
            r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/"
                xmp:Rating="4" xmp:Label="Green"/></rdf:RDF>"#,
        )
        .unwrap();
        let mut library = Library::open(&workspace.catalog()).unwrap();
        let import = library
            .begin_import(PhotoImportMode::Add, &workspace.card(), None)
            .unwrap();
        let service = IndexService::new(workspace.config());
        let (feed, fed) = mpsc::channel();
        let _handle = service.import_with_metadata(import, &workspace.card(), fed, None, adopt);
        feed.send(vec![source]).unwrap();
        drop(feed);
        loop {
            if let IndexEvent::Import {
                change: SyncChange::Finished { outcome, .. },
                ..
            } = service.next_event(Duration::from_secs(120)).unwrap()
            {
                assert_eq!(outcome, ScanOutcome::Completed);
                break;
            }
        }
        let photos = library
            .import_photos(import, &PhotoFilter::default())
            .unwrap();
        assert_eq!(photos.len(), 1);
        assert_eq!(photos[0].culling.rating, if adopt { 4 } else { 0 });
        assert_eq!(
            photos[0].culling.color_label,
            if adopt {
                catalog_sqlite::ColorLabel::Green
            } else {
                catalog_sqlite::ColorLabel::None
            }
        );
        assert_eq!(
            library
                .photo_details(&photos[0].id)
                .unwrap()
                .unwrap()
                .descriptive()
                .rating,
            Some(4),
            "the import choice does not discard file metadata"
        );
    }
}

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
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("add");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let import = library
        .begin_import(PhotoImportMode::Add, &workspace.card(), None)
        .expect("begin");
    drop(library);

    let service = IndexService::new(workspace.config());
    let (feed, fed) = mpsc::channel();
    let _handle = service.import(import, &workspace.card(), fed, None);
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
    require_raw_fixtures!(FIXTURES);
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
    let handle = service.import(import, &workspace.card(), fed, None);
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

/// Runs an Add import of `choice` from `folder` to its end.
fn import_with_choice(
    service: &IndexService,
    library: &mut Library,
    folder: &Path,
    choice: ImportChoice,
) {
    let import = library
        .begin_import(PhotoImportMode::Add, folder, None)
        .expect("begin");
    let (feed, fed) = mpsc::channel();
    let _handle = service.import(import, folder, fed, Some(choice.clone()));
    feed.send(choice.checked).expect("feed");
    drop(feed);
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
}

/// Scans `folder` again, as clicking it in FOLDERS does, to its end.
fn scan_again(service: &mut IndexService, folder: &Path) {
    service.scan(folder);
    loop {
        if let Some(IndexEvent::Finished { .. }) = service.next_event(Duration::from_secs(120)) {
            break;
        }
    }
}

fn catalogued_names(library: &Library) -> Vec<String> {
    let mut names: Vec<String> = library
        .all_photos(&PhotoFilter::default())
        .expect("photos")
        .into_iter()
        .map(|photo| photo.file_name)
        .collect();
    names.sort();
    names
}

#[test]
fn what_an_add_left_out_stays_out_when_the_folder_is_scanned_or_synced() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("partial");
    // The card's top holds two more photos beside DCIM/100CANON's three.
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let card = workspace.card();
    let (top_a, top_b) = (card.join("TOP_A.RAF"), card.join("TOP_B.PEF"));
    fs::copy(fixtures.join(FIXTURES[0]), &top_a).expect("fixture");
    fs::copy(fixtures.join(FIXTURES[2]), &top_b).expect("fixture");
    let dcim = card.join("DCIM/100CANON");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let mut service = IndexService::new(workspace.config());

    // Without subfolders: TOP_A checked, TOP_B not; DCIM is not listed.
    import_with_choice(
        &service,
        &mut library,
        &card,
        ImportChoice {
            folder: card.clone(),
            subfolders: false,
            checked: vec![top_a.clone()],
            unchecked: vec![top_b.clone()],
            unlisted: vec![card.join("DCIM")],
        },
    );
    assert_eq!(catalogued_names(&library), ["TOP_A.RAF"]);
    scan_again(&mut service, &card);
    assert_eq!(catalogued_names(&library), ["TOP_A.RAF"], "a scan");
    let canonical = |path: &Path| fs::canonicalize(path).expect("canonical");
    let excluded = library
        .import_excluded(&[
            canonical(&top_a),
            canonical(&top_b),
            canonical(&dcim.join(FIXTURES[1])),
        ])
        .expect("excluded");
    assert_eq!(excluded.len(), 2, "{excluded:?}");
    assert!(!excluded.contains(&canonical(&top_a)));

    // With subfolders: one DCIM photo checked, the rest (TOP_B too) not.
    import_with_choice(
        &service,
        &mut library,
        &card,
        ImportChoice {
            folder: card.clone(),
            subfolders: true,
            checked: vec![dcim.join(FIXTURES[1])],
            unchecked: vec![
                top_b.clone(),
                dcim.join(FIXTURES[0]),
                dcim.join(FIXTURES[2]),
            ],
            unlisted: Vec::new(),
        },
    );
    let two = ["TOP_A.RAF", FIXTURES[1]];
    let mut two = two.map(str::to_owned).to_vec();
    two.sort();
    assert_eq!(catalogued_names(&library), two);
    scan_again(&mut service, &card);
    assert_eq!(catalogued_names(&library), two, "a scan");
    let volume = library.catalogued_folders().expect("folders")[0]
        .root
        .volume;
    service.sync(volume, Some(canonical(&card)));
    assert!(service.wait_synced(Duration::from_secs(120)));
    assert_eq!(catalogued_names(&library), two, "a sync");
    assert_eq!(library.missing_count().expect("missing"), 0);

    // Checking TOP_B later lets it in, and it stays in.
    import_with_choice(
        &service,
        &mut library,
        &card,
        ImportChoice {
            folder: card.clone(),
            subfolders: false,
            checked: vec![top_b.clone()],
            unchecked: Vec::new(),
            unlisted: vec![card.join("DCIM")],
        },
    );
    scan_again(&mut service, &card);
    assert_eq!(catalogued_names(&library).len(), 3);
    // DCIM has a catalogued photo, so leaving it unlisted did not leave it
    // out: a new photo there comes in with a sync.
    fs::copy(fixtures.join(FIXTURES[0]), dcim.join("NEW_0001.RAF")).expect("fixture");
    service.sync(volume, Some(canonical(&card)));
    assert!(service.wait_synced(Duration::from_secs(120)));
    let names = catalogued_names(&library);
    assert_eq!(names.len(), 4, "{names:?}");
    assert!(names.contains(&"NEW_0001.RAF".to_owned()), "{names:?}");
    assert!(
        library
            .import_excluded(&[canonical(&top_b)])
            .expect("excluded")
            .is_empty()
    );
}

/// Scans `folder` as opening it by path does, to its end.
fn scan_explicitly(service: &mut IndexService, folder: &Path) {
    service.scan_explicitly(folder);
    loop {
        if let Some(IndexEvent::Finished { .. }) = service.next_event(Duration::from_secs(120)) {
            break;
        }
    }
}

#[test]
fn a_folder_imported_or_opened_explicitly_lets_in_what_was_left_out_above_it() {
    require_raw_fixtures!(FIXTURES);
    let workspace = Workspace::new("lifted");
    let card = workspace.card();
    let dcim = card.join("DCIM/100CANON");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let canonical = |path: &Path| fs::canonicalize(path).expect("canonical");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let mut service = IndexService::new(workspace.config());

    // The card without subfolders: nothing on top, DCIM left out.
    fs::copy(fixtures.join(FIXTURES[1]), card.join("TOP.RAF")).expect("fixture");
    import_with_choice(
        &service,
        &mut library,
        &card,
        ImportChoice {
            folder: card.clone(),
            subfolders: false,
            checked: vec![card.join("TOP.RAF")],
            unchecked: Vec::new(),
            unlisted: vec![card.join("DCIM")],
        },
    );
    scan_again(&mut service, &card);
    assert_eq!(catalogued_names(&library), ["TOP.RAF"]);

    // DCIM/100CANON without subfolders, one photo checked: the folder is
    // in again, its two unchecked photos are not, and a new one comes in.
    import_with_choice(
        &service,
        &mut library,
        &dcim,
        ImportChoice {
            folder: dcim.clone(),
            subfolders: false,
            checked: vec![dcim.join(FIXTURES[0])],
            unchecked: vec![dcim.join(FIXTURES[1]), dcim.join(FIXTURES[2])],
            unlisted: Vec::new(),
        },
    );
    fs::copy(fixtures.join(FIXTURES[0]), dcim.join("NEW_0001.RAF")).expect("fixture");
    scan_again(&mut service, &card);
    let mut expected = vec![FIXTURES[0], "NEW_0001.RAF", "TOP.RAF"];
    expected.sort_unstable();
    assert_eq!(catalogued_names(&library), expected);
    let unchecked = [
        canonical(&dcim.join(FIXTURES[1])),
        canonical(&dcim.join(FIXTURES[2])),
    ];
    assert_eq!(
        library.import_excluded(&unchecked).expect("excluded").len(),
        2
    );

    // Opening the card by path lets everything in.
    scan_explicitly(&mut service, &card);
    assert_eq!(catalogued_names(&library).len(), 5);
    assert!(
        library
            .import_excluded(&unchecked)
            .expect("excluded")
            .is_empty()
    );

    // Left out again, then the card removed from the catalog: its
    // exclusions go with it, and come back with an undo.
    import_with_choice(
        &service,
        &mut library,
        &dcim,
        ImportChoice {
            folder: dcim.clone(),
            subfolders: false,
            checked: vec![dcim.join(FIXTURES[0])],
            unchecked: vec![dcim.join("NEW_0001.RAF")],
            unlisted: Vec::new(),
        },
    );
    let new = [canonical(&dcim.join("NEW_0001.RAF"))];
    let ids: Vec<_> = library
        .all_photos(&PhotoFilter::default())
        .expect("photos")
        .into_iter()
        .map(|photo| photo.id)
        .collect();
    let volume = library.catalogued_folders().expect("folders")[0]
        .root
        .volume;
    let roots = library.roots_within(volume, None).expect("roots");
    let removed = library.remove_photos(&ids, &roots).expect("remove");
    assert!(library.import_excluded(&new).expect("excluded").is_empty());
    library.restore_removed(&removed).expect("undo");
    assert_eq!(library.import_excluded(&new).expect("excluded").len(), 1);
}
