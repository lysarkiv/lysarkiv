use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    FileIdentity, IMPORTS_KEPT, LIBRARY_COMPONENT_VERSION, Library, PhotoFilter, PhotoId,
    PhotoImportMode, SourceFile,
};
use rusqlite::Connection;

mod common;
use common::DOWNGRADE_TO_V11;

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-imports-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("photos")).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical workspace"))
    }

    fn catalog(&self) -> PathBuf {
        self.0.join("catalog.sqlite3")
    }

    fn photos(&self) -> PathBuf {
        self.0.join("photos")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Registers `count` photos in the workspace's photo folder.
fn register(workspace: &Workspace, library: &mut Library, count: usize) -> Vec<PhotoId> {
    let root = library.open_root(&workspace.photos()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let files: Vec<SourceFile> = (0..count)
        .map(|index| {
            let path = workspace.photos().join(format!("{index:03}.raf"));
            fs::write(&path, b"raw").expect("source");
            SourceFile {
                path,
                identity: FileIdentity {
                    byte_size: 3,
                    modified_ns: index as i64,
                    change_token: format!("c{index}"),
                },
            }
        })
        .collect();
    library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect()
}

fn names(library: &Library, import: catalog_sqlite::PhotoImportId) -> Vec<String> {
    library
        .import_photos(import, &PhotoFilter::default())
        .expect("photos")
        .into_iter()
        .map(|photo| photo.file_name)
        .collect()
}

#[test]
fn an_import_logs_its_photos_and_is_the_previous_import_after_a_reopen() {
    let workspace = Workspace::new("log");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    assert!(library.last_import().expect("last").is_none());
    let ids = register(&workspace, &mut library, 4);

    let import = library
        .begin_import(PhotoImportMode::Add, &workspace.photos(), None)
        .expect("begin");
    library
        .add_import_photos(import, &[ids[2].clone(), ids[0].clone()])
        .expect("add");
    // Adding again changes nothing.
    library
        .add_import_photos(import, &[ids[0].clone()])
        .expect("again");
    let running = library.last_import().expect("last").expect("import");
    assert_eq!(running.finished_unix_ms, None);
    library.finish_import(import).expect("finish");
    drop(library);

    let library = Library::open(&workspace.catalog()).expect("reopen");
    let last = library.last_import().expect("last").expect("import");
    assert_eq!(last.id, import);
    assert_eq!(last.mode, PhotoImportMode::Add);
    assert_eq!(last.source, workspace.photos());
    assert_eq!(last.destination, None);
    assert_eq!(last.photos, 2);
    assert!(last.finished_unix_ms.is_some());
    assert_eq!(names(&library, import), ["000.raf", "002.raf"]);
}

#[test]
fn only_the_last_imports_keep_their_photos() {
    let workspace = Workspace::new("prune");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let ids = register(&workspace, &mut library, 1);
    let destination = workspace.0.join("Pictures");
    let first = library
        .begin_import(
            PhotoImportMode::Copy,
            &workspace.photos(),
            Some(&destination),
        )
        .expect("begin");
    library.add_import_photos(first, &ids).expect("add");
    for _ in 0..IMPORTS_KEPT {
        let later = library
            .begin_import(PhotoImportMode::Add, &workspace.photos(), None)
            .expect("begin");
        library.add_import_photos(later, &ids).expect("add");
    }
    assert!(names(&library, first).is_empty());
    let last = library.last_import().expect("last").expect("import");
    assert_eq!(last.photos, 1);
    assert_eq!(last.mode, PhotoImportMode::Add);
    let card = workspace.0.join("card");
    library
        .begin_import(PhotoImportMode::Add, &card, None)
        .expect("begin");
    assert_eq!(
        library.recent_import_sources(5).expect("recent"),
        vec![card, workspace.photos()]
    );
    assert_eq!(library.recent_import_sources(1).expect("recent").len(), 1);
}

#[test]
fn removing_a_photo_drops_it_from_its_import() {
    let workspace = Workspace::new("remove");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let ids = register(&workspace, &mut library, 2);
    let import = library
        .begin_import(PhotoImportMode::Add, &workspace.photos(), None)
        .expect("begin");
    library.add_import_photos(import, &ids).expect("add");
    let removed = library.remove_photos(&ids[..1], &[]).expect("remove");
    assert_eq!(names(&library, import), ["001.raf"]);
    // Undoing the removal puts it back in its import.
    library.restore_removed(&removed).expect("restore");
    assert_eq!(names(&library, import), ["000.raf", "001.raf"]);
}

#[test]
fn catalogued_paths_are_the_ones_the_catalog_has() {
    let workspace = Workspace::new("paths");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    register(&workspace, &mut library, 2);
    let paths = vec![
        workspace.photos().join("000.raf"),
        workspace.photos().join("005.raf"),
        workspace.0.join("elsewhere/001.raf"),
    ];
    let found = library.catalogued_paths(&paths).expect("paths");
    assert_eq!(found.len(), 1);
    assert!(found.contains(&paths[0]));
}

#[test]
fn a_library_v11_catalog_gains_the_import_log() {
    let workspace = Workspace::new("v11");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let ids = register(&workspace, &mut library, 1);
    drop(library);
    let raw = Connection::open(workspace.catalog()).expect("raw");
    raw.execute_batch(DOWNGRADE_TO_V11).expect("downgrade");
    drop(raw);

    let mut library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    assert_eq!(LIBRARY_COMPONENT_VERSION, 13);
    assert!(library.last_import().expect("last").is_none());
    let import = library
        .begin_import(PhotoImportMode::Add, &workspace.photos(), None)
        .expect("begin");
    library.add_import_photos(import, &ids).expect("add");
    assert_eq!(names(&library, import), ["000.raf"]);
}

#[test]
fn copy_duplicates_are_looked_up_by_name_and_size() {
    use catalog_sqlite::{ImportTwin, IndexOutcome, IndexedPhoto, PhotoMetadata, ScanOutcome};

    let workspace = Workspace::new("twins");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.photos()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let identity = |size: u64| FileIdentity {
        byte_size: size,
        modified_ns: 1,
        change_token: format!("c{size}"),
    };
    let files: Vec<SourceFile> = [("IMG_0001.CR3", 3), ("IMG_0002.CR3", 5)]
        .into_iter()
        .map(|(name, size)| {
            let path = workspace.photos().join(name);
            fs::write(&path, vec![0; size as usize]).expect("source");
            SourceFile {
                path,
                identity: identity(size),
            }
        })
        .collect();
    let registered = library.register(scan, &files).expect("register");
    // The first is indexed (capture time and fingerprint known), the
    // second not yet.
    library
        .record_indexed(
            scan,
            &[IndexedPhoto {
                id: registered[0].photo.id.clone(),
                identity: identity(3),
                fingerprint: Some("sha256-headtail-v1:abc".to_owned()),
                outcome: IndexOutcome::Indexed {
                    extractor_version: 3,
                    metadata: Box::new(PhotoMetadata {
                        capture_time: Some("2026-12-12T09:30:00".to_owned()),
                        orientation: 1,
                        ..PhotoMetadata::default()
                    }),
                    details: None,
                    thumbnail: None,
                },
            }],
        )
        .expect("record");
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");

    let twins = library
        .import_twins(&[
            ("IMG_0001.CR3".to_owned(), 3),
            ("IMG_0002.CR3".to_owned(), 5),
            ("IMG_0002.CR3".to_owned(), 6),
            ("IMG_0003.CR3".to_owned(), 3),
        ])
        .expect("twins");
    assert_eq!(twins.len(), 2);
    assert_eq!(
        twins[&("IMG_0001.CR3".to_owned(), 3)],
        [ImportTwin {
            capture_time: Some("2026-12-12T09:30:00".to_owned()),
            fingerprint: Some("sha256-headtail-v1:abc".to_owned()),
        }]
    );
    assert_eq!(
        twins[&("IMG_0002.CR3".to_owned(), 5)],
        [ImportTwin::default()]
    );
}
