mod common;

#[test]
fn v15_migration_preserves_photos_and_does_not_adopt_old_file_culling() {
    let workspace = Workspace::new("v16-sidecars");
    let mut library = Library::open(&workspace.catalog()).unwrap();
    let path = workspace.source("a.raf");
    let root = library.open_root(&workspace.root()).unwrap();
    let scan = library.begin_scan(root.id).unwrap();
    let id = library.register(scan, &[file(&path, 10, 1)]).unwrap()[0]
        .photo
        .id
        .clone();
    drop(library);
    let raw = Connection::open(workspace.catalog()).unwrap();
    raw.execute_batch(common::DOWNGRADE_TO_V16).unwrap();
    raw.execute_batch(
        "DROP TABLE photo_sidecars;
         ALTER TABLE photos DROP COLUMN import_file_culling;
         UPDATE catalog_components SET version = 15 WHERE component = 'library';",
    )
    .unwrap();
    drop(raw);
    let mut library = Library::open(&workspace.catalog()).unwrap();
    assert!(library.sidecar_stamps(&id).unwrap().is_empty());
    index_with_details(
        &mut library,
        scan,
        &id,
        10,
        1,
        details_with(Descriptive {
            rating: Some(5),
            label: Some("Red".into()),
            ..Default::default()
        }),
    );
    assert_eq!(
        library.photo(&id).unwrap().unwrap().culling,
        Culling::default()
    );
    let raw = Connection::open(workspace.catalog()).unwrap();
    let version: i64 = raw
        .query_row(
            "SELECT version FROM catalog_components WHERE component = 'library'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(version, LIBRARY_COMPONENT_VERSION);
    assert!(
        catalog_backups(&workspace.catalog())
            .unwrap()
            .iter()
            .any(|path| path.to_string_lossy().contains("before-library-v16"))
    );
    assert_eq!(
        raw.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap(),
        0
    );
}

#[test]
fn file_culling_is_optional_first_index_only_and_never_replaces_reviewed_values() {
    let workspace = Workspace::new("file-culling");
    let mut library = Library::open(&workspace.catalog()).unwrap();
    let paths: Vec<_> = (0..5)
        .map(|i| workspace.source(&format!("{i}.raf")))
        .collect();
    let root = library.open_root(&workspace.root()).unwrap();
    let scan = library.begin_scan(root.id).unwrap();
    let files: Vec<_> = paths.iter().map(|path| file(path, 10, 1)).collect();
    let ids: Vec<_> = library
        .register(scan, &files)
        .unwrap()
        .into_iter()
        .map(|entry| entry.photo.id)
        .collect();
    for (index, id) in ids.iter().enumerate() {
        library.set_import_file_culling(id, index != 1).unwrap();
    }
    library.set_rating(&ids[2..3], 0).unwrap();
    for (index, id) in ids.iter().enumerate() {
        index_with_details(
            &mut library,
            scan,
            id,
            10,
            1,
            details_with(Descriptive {
                rating: Some(if index == 3 {
                    -1
                } else if index == 4 {
                    0
                } else {
                    4
                }),
                label: Some(if index == 4 { "Custom" } else { "Red" }.into()),
                ..Default::default()
            }),
        );
    }
    let first = library.photo(&ids[0]).unwrap().unwrap();
    assert_eq!(first.culling.rating, 4);
    assert!(
        !first.culling.reviewed,
        "file marks are not culling done here"
    );
    assert_eq!(first.culling.color_label, ColorLabel::Red);
    assert_eq!(
        library.photo(&ids[1]).unwrap().unwrap().culling,
        Culling::default()
    );
    assert_eq!(library.photo(&ids[2]).unwrap().unwrap().culling.rating, 0);
    assert_eq!(library.photo(&ids[3]).unwrap().unwrap().culling.rating, 0);
    assert_eq!(
        library.photo(&ids[4]).unwrap().unwrap().culling,
        Culling::default()
    );
    index_with_details(
        &mut library,
        scan,
        &ids[0],
        10,
        1,
        details_with(Descriptive {
            rating: Some(1),
            label: Some("Blue".into()),
            ..Default::default()
        }),
    );
    assert_eq!(
        library.photo(&ids[0]).unwrap().unwrap().culling,
        first.culling
    );
}

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    Availability, CacheEntry, CatalogError, ColorLabel, Culling, EditCatalog, ExposureTime,
    FileIdentity, Flag, IndexOutcome, IndexState, IndexedPhoto, KeywordTarget,
    LIBRARY_COMPONENT_VERSION, Library, PhotoDetails, PhotoFilter, PhotoId, PhotoMetadata,
    PreviewKind, PreviewOrigin, RETAINED_BACKUPS, ScanOutcome, ScanRegistration, SourceFile,
    catalog_backups,
};
use common::DOWNGRADE_TO_V6;
use develop_settings::{ControlId, DevelopSettings, EditDocument, EditHistory, control};
use photo_metadata::{Descriptive, DescriptiveEdits, EditField};
use rusqlite::{Connection, params};

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-library-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical workspace"))
    }

    fn catalog(&self) -> PathBuf {
        self.0.join("catalog.sqlite3")
    }

    fn root(&self) -> PathBuf {
        let root = self.0.join("photos");
        fs::create_dir_all(&root).expect("root");
        root
    }

    fn source(&self, relative: &str) -> PathBuf {
        let path = self.root().join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(&path, b"raw").expect("source");
        path
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn identity(size: u64, modified_ns: i64) -> FileIdentity {
    FileIdentity {
        byte_size: size,
        modified_ns,
        change_token: format!("ctime-{modified_ns}"),
    }
}

fn file(path: &Path, size: u64, modified_ns: i64) -> SourceFile {
    SourceFile {
        path: path.to_path_buf(),
        identity: identity(size, modified_ns),
    }
}

fn metadata(orientation: u16) -> PhotoMetadata {
    PhotoMetadata {
        capture_time: Some("2024-05-01T10:20:30".to_owned()),
        capture_utc_offset: Some("+02:00".to_owned()),
        make: Some("FUJIFILM".to_owned()),
        model: Some("GFX 50R".to_owned()),
        lens: Some("GF63mmF2.8 R WR".to_owned()),
        iso: Some(200),
        f_number: Some(5.6),
        exposure_time: Some(ExposureTime {
            numerator: 1,
            denominator: 250,
        }),
        focal_length_mm: Some(63.0),
        orientation,
        width: Some(8256),
        height: Some(6192),
        in_camera_aspect: Some((1, 1)),
    }
}

fn thumbnail(key: &str, fingerprint: &str) -> CacheEntry {
    CacheEntry {
        kind: PreviewKind::Thumbnail,
        storage: catalog_sqlite::Storage::Cache,
        cache_key: key.to_owned(),
        pipeline_version: 1,
        origin: PreviewOrigin::Embedded,
        width: 384,
        height: 256,
        byte_size: 12_345,
        source_fingerprint: fingerprint.to_owned(),
        edit_revision: None,
    }
}

fn indexed(id: &PhotoId, identity: FileIdentity, key: &str) -> IndexedPhoto {
    IndexedPhoto {
        id: id.clone(),
        identity,
        fingerprint: Some(format!("fp-{key}")),
        outcome: IndexOutcome::Indexed {
            extractor_version: 1,
            metadata: Box::new(metadata(1)),
            details: None,
            thumbnail: Some(thumbnail(key, &format!("fp-{key}"))),
        },
    }
}

#[test]
fn a_scan_keeps_an_index_only_when_the_change_time_and_fingerprint_allow_it() {
    let workspace = Workspace::new("change-time");
    let mut library = Library::open(&workspace.catalog()).unwrap();
    let root = library.open_root(&workspace.root()).unwrap();
    for (name, size, mtime, token, sample, expected_reads, keeps_index) in [
        ("unchanged", 10, 1, "1:2:3.0", Some("fp-a"), 0, true),
        ("permission", 10, 1, "1:2:4.0", Some("fp-a"), 1, true),
        ("content", 10, 1, "1:2:4.0", Some("fp-b"), 1, false),
        ("unreadable", 10, 1, "1:2:4.0", None, 1, false),
        ("mtime", 10, 2, "1:2:4.0", Some("fp-a"), 0, false),
        ("size", 20, 1, "1:2:4.0", Some("fp-a"), 0, false),
        ("replaced", 10, 1, "1:3:4.0", Some("fp-a"), 0, false),
    ] {
        let path = workspace.source(&format!("{name}.raf"));
        let mut source = file(&path, 10, 1);
        source.identity.change_token = "1:2:3.0".into();
        let scan = library.begin_scan(root.id).unwrap();
        let id = library
            .register(scan, std::slice::from_ref(&source))
            .unwrap()[0]
            .photo
            .id
            .clone();
        let before = library
            .record_indexed(scan, &[indexed(&id, source.identity, "a")])
            .unwrap()
            .pop()
            .unwrap();
        source.identity = FileIdentity {
            byte_size: size,
            modified_ns: mtime,
            change_token: token.into(),
        };
        let mut reads = 0;
        let (registered, _) = library
            .register_scanned(
                scan,
                std::slice::from_ref(&source),
                ScanRegistration::All,
                |_| {
                    reads += 1;
                    sample.map(str::to_owned)
                },
            )
            .unwrap();
        let entry = &registered[0];
        assert_eq!(reads, expected_reads, "{name}");
        assert_eq!(entry.photo.id, id, "{name}");
        assert_eq!(
            entry.photo.identity.as_ref(),
            Some(&source.identity),
            "{name}"
        );
        assert_eq!(entry.needs_index, !keeps_index, "{name}");
        if keeps_index {
            assert_eq!(entry.photo.index_state, IndexState::Indexed, "{name}");
            assert_eq!(entry.photo.fingerprint, before.fingerprint, "{name}");
            assert_eq!(entry.photo.thumbnail, before.thumbnail, "{name}");
            assert_eq!(entry.photo.metadata, before.metadata, "{name}");
        } else {
            assert_eq!(entry.photo.index_state, IndexState::Pending, "{name}");
            assert_eq!(entry.photo.fingerprint, None, "{name}");
        }
    }
}

fn exposure_document(values: &[f32]) -> EditDocument {
    let spec = control(ControlId::EXPOSURE.as_str()).expect("exposure");
    let mut document = EditDocument::new(DevelopSettings::default(), EditHistory::new(50));
    for value in values {
        document.preview(spec, *value).expect("preview");
        assert!(document.commit_control(spec));
    }
    document
}

/// The catalog exactly as #38 (develop component v1, no library component)
/// wrote it, with one edited photo carrying two history steps, one undone.
fn create_develop_v1_catalog(path: &Path, source: &Path) -> (String, DevelopSettings) {
    let connection = Connection::open(path).expect("create");
    connection
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE catalog_components (
                 component TEXT PRIMARY KEY,
                 version INTEGER NOT NULL CHECK (version >= 1)
             ) WITHOUT ROWID;
             CREATE TABLE photos (
                 id TEXT PRIMARY KEY,
                 source_path TEXT NOT NULL UNIQUE,
                 created_unix_ms INTEGER NOT NULL
             ) WITHOUT ROWID;
             CREATE TABLE develop_state (
                 photo_id TEXT PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
                 settings_json TEXT NOT NULL,
                 schema_version INTEGER NOT NULL CHECK (schema_version >= 1),
                 process_version INTEGER NOT NULL CHECK (process_version >= 1),
                 history_cursor INTEGER NOT NULL CHECK (history_cursor >= 0),
                 history_next_seq INTEGER NOT NULL CHECK (history_next_seq >= 1),
                 updated_unix_ms INTEGER NOT NULL
             ) WITHOUT ROWID;
             CREATE INDEX develop_state_process ON develop_state(process_version);
             CREATE TABLE develop_history (
                 photo_id TEXT NOT NULL
                     REFERENCES develop_state(photo_id) ON DELETE CASCADE,
                 seq INTEGER NOT NULL CHECK (seq >= 1),
                 label TEXT NOT NULL,
                 before_json TEXT NOT NULL,
                 after_json TEXT NOT NULL,
                 created_unix_ms INTEGER NOT NULL,
                 PRIMARY KEY (photo_id, seq)
             ) WITHOUT ROWID;
             INSERT INTO catalog_components VALUES ('develop', 1);",
        )
        .expect("develop v1 schema");
    let mut document = exposure_document(&[1.0, 2.0]);
    assert!(document.undo());
    let committed = document.committed().clone();
    let id = "1b4e28ba-2fa1-11d2-883f-0016d3cca427";
    let source = fs::canonicalize(source).expect("canonical");
    connection
        .execute(
            "INSERT INTO photos VALUES (?1, ?2, 1)",
            params![id, source.to_str().expect("utf8")],
        )
        .expect("photo");
    connection
        .execute(
            "INSERT INTO photos VALUES ('unedited', '/Volumes/Gone/b.pef', 2)",
            [],
        )
        .expect("photo");
    connection
        .execute(
            "INSERT INTO develop_state VALUES (?1, ?2, 1, 1, ?3, ?4, 3)",
            params![
                id,
                committed.encode(),
                document.history().cursor() as i64,
                document.history().next_seq() as i64
            ],
        )
        .expect("state");
    for entry in document.history().entries() {
        connection
            .execute(
                "INSERT INTO develop_history VALUES (?1, ?2, ?3, ?4, ?5, 4)",
                params![
                    id,
                    entry.seq as i64,
                    entry.label,
                    entry.before.encode(),
                    entry.after.encode()
                ],
            )
            .expect("history");
    }
    (id.to_owned(), committed)
}

#[test]
fn a_develop_v1_catalog_migrates_with_ids_edits_history_and_a_backup() {
    let workspace = Workspace::new("migrate");
    let source = workspace.source("2024/a.raf");
    let (id, committed) = create_develop_v1_catalog(&workspace.catalog(), &source);

    let before = fs::read(workspace.catalog()).expect("old catalog");
    catalog_sqlite::check_catalog(&workspace.catalog()).expect("read-only preflight accepts v1");
    assert_eq!(fs::read(workspace.catalog()).expect("unchanged"), before);
    let library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    let photo = library
        .photo(&PhotoId::from_catalog(id.clone()))
        .expect("query")
        .expect("photo kept");
    assert_eq!(photo.path, fs::canonicalize(&source).expect("canonical"));
    assert_eq!(photo.file_name, "a.raf");
    assert_eq!(photo.format, "raf");
    assert_eq!(photo.index_state, IndexState::Pending);
    assert_eq!(photo.availability, Availability::Online);
    assert!(photo.has_develop_state);
    assert!(photo.identity.is_none());
    assert!(!photo.culling.reviewed);
    drop(library);

    let backups = catalog_backups(&workspace.catalog()).expect("backups");
    assert_eq!(backups.len(), 1, "{backups:?}");
    let name = backups[0].file_name().unwrap().to_str().unwrap();
    assert!(name.ends_with("-before-library-v1"), "{name}");
    let backup = Connection::open(&backups[0]).expect("backup");
    let (components, photo_columns): (i64, i64) = backup
        .query_row(
            "SELECT (SELECT COUNT(*) FROM catalog_components),
                    (SELECT COUNT(*) FROM pragma_table_info('photos'))",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("backup shape");
    assert_eq!(
        (components, photo_columns),
        (1, 3),
        "backup is pre-migration"
    );

    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("edit catalog");
    assert_eq!(
        catalog.photo_for_source(&source).expect("photo").as_str(),
        id
    );
    let document = catalog
        .load(&PhotoId::from_catalog(id.clone()))
        .expect("load");
    assert_eq!(document.committed(), &committed);
    assert_eq!(document.history().len(), 2);
    assert_eq!(document.history().cursor(), 1);
    let mut redo = document.clone();
    assert!(redo.redo(), "the undone step is still redoable");

    let connection = Connection::open(workspace.catalog()).expect("inspect");
    let violations: i64 = connection
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .expect("fk check");
    assert_eq!(violations, 0);
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity");
    assert_eq!(integrity, "ok");
    drop(catalog);

    Library::open(&workspace.catalog()).expect("reopen");
    assert_eq!(
        catalog_backups(&workspace.catalog())
            .expect("backups")
            .len(),
        1,
        "an up-to-date catalog is not backed up again"
    );
}

/// Library v2 (#87) only adds the in-camera aspect columns: photos stay
/// indexed, keep their culling, edits, metadata and thumbnail, and report the
/// extractor version that wrote their metadata so the indexer can re-read it
/// in the background.
#[test]
fn a_library_v1_catalog_gains_the_aspect_and_keeps_culling_and_edits() {
    let workspace = Workspace::new("library-v2");
    let raf = workspace.source("a.raf");
    let pef = workspace.source("b.pef");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.root()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let ids: Vec<PhotoId> = library
        .register(scan, &[file(&raf, 10, 1), file(&pef, 20, 2)])
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    library
        .record_indexed(
            scan,
            &[
                indexed(&ids[0], identity(10, 1), "a"),
                indexed(&ids[1], identity(20, 2), "b"),
            ],
        )
        .expect("record");
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    library.set_flag(&ids[0..1], Flag::Picked).expect("pick");
    library.set_rating(&ids[0..1], 4).expect("rate");
    library
        .set_color_label(&ids[1..2], ColorLabel::Green)
        .expect("label");
    let document = exposure_document(&[0.5, 1.0]);
    EditCatalog::open(&workspace.catalog())
        .expect("edits")
        .save(&ids[0], &document)
        .expect("save");
    let photo = |library: &Library, id: &PhotoId| library.photo(id).expect("query").expect("photo");
    let before = [photo(&library, &ids[0]), photo(&library, &ids[1])];
    drop(library);
    // Back to v1: no aspect columns.
    Connection::open(workspace.catalog())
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
             UPDATE catalog_components SET version = 1 WHERE component = 'library';"
        ))
        .expect("downgrade");

    let mut library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    let backups = catalog_backups(&workspace.catalog()).expect("backups");
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert!(
        backups[0].to_str().unwrap().ends_with("-before-library-v2"),
        "{backups:?}"
    );
    for (id, before) in ids.iter().zip(&before) {
        let after = photo(&library, id);
        assert_eq!(after.index_state, IndexState::Indexed, "nothing re-queued");
        assert_eq!(after.culling, before.culling, "culling kept");
        assert!(after.has_develop_state == before.has_develop_state);
        assert_eq!(after.thumbnail, before.thumbnail, "thumbnail kept");
        let without_aspect = before.metadata.clone().map(|metadata| PhotoMetadata {
            in_camera_aspect: None,
            ..metadata
        });
        assert_eq!(after.metadata, without_aspect, "metadata kept");
    }
    assert!(photo(&library, &ids[0]).culling.flag == Flag::Picked);
    let edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let reloaded = edits.load(&ids[0]).expect("edits survive");
    assert_eq!(reloaded.committed(), document.committed());
    assert_eq!(
        reloaded.history().entries().collect::<Vec<_>>(),
        document.history().entries().collect::<Vec<_>>(),
        "history kept"
    );
    assert_eq!(reloaded.history().cursor(), document.history().cursor());

    // The next scan reports the old extractor without re-queueing; the
    // indexer's re-read then records the aspect.
    let scan = library.begin_scan(root.id).expect("rescan");
    let registered = library
        .register(scan, &[file(&raf, 10, 1), file(&pef, 20, 2)])
        .expect("register again");
    assert!(!registered[0].needs_index && !registered[1].needs_index);
    assert_eq!(registered[0].extractor_version, Some(1));
    let mut reread = indexed(&ids[0], identity(10, 1), "a");
    if let IndexOutcome::Indexed {
        extractor_version, ..
    } = &mut reread.outcome
    {
        *extractor_version = 2;
    }
    library.record_indexed(scan, &[reread]).expect("re-read");
    let a = photo(&library, &ids[0]);
    assert_eq!(a.index_state, IndexState::Indexed);
    assert_eq!(a.metadata.unwrap().in_camera_aspect, Some((1, 1)));
    assert_eq!(a.culling, before[0].culling);
    let registered = library
        .register(scan, &[file(&raf, 10, 1)])
        .expect("register a third time");
    assert_eq!(registered[0].extractor_version, Some(2));
}

/// Library v3 (#191) only adds `details_json`: photos stay indexed with
/// their culling, metadata and thumbnail and have no details until the
/// indexer's re-read stores them; they are read on demand, and a document
/// that cannot be decoded reads as absent.
#[test]
fn a_library_v2_catalog_gains_details_read_on_demand() {
    let workspace = Workspace::new("library-v3");
    let raf = workspace.source("a.raf");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.root()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let id = library
        .register(scan, &[file(&raf, 10, 1)])
        .expect("register")
        .remove(0)
        .photo
        .id;
    library
        .record_indexed(scan, &[indexed(&id, identity(10, 1), "a")])
        .expect("record");
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    library
        .set_rating(std::slice::from_ref(&id), 3)
        .expect("rate");
    let before = library.photo(&id).expect("query").expect("photo");
    drop(library);
    Connection::open(workspace.catalog())
        .expect("raw")
        .execute_batch(&format!(
            "{DOWNGRADE_TO_V6}
             DROP TABLE lightroom_links;
             DROP TABLE lightroom_imports;
             DROP TABLE photo_descriptive_edits;
             ALTER TABLE photo_metadata DROP COLUMN descriptive_json;
             ALTER TABLE photo_metadata DROP COLUMN details_json;
             UPDATE catalog_components SET version = 2 WHERE component = 'library';"
        ))
        .expect("downgrade");

    let mut library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    let backups = catalog_backups(&workspace.catalog()).expect("backups");
    assert!(
        backups
            .iter()
            .any(|backup| backup.to_str().unwrap().ends_with("-before-library-v3")),
        "{backups:?}"
    );
    assert_eq!(library.photo(&id).expect("query"), Some(before.clone()));
    assert_eq!(library.photo_details(&id).expect("details"), None);

    let details = PhotoDetails {
        camera: photo_metadata::CameraDetails {
            serial_number: Some("93050060".into()),
            ..Default::default()
        },
        fujifilm: Some(photo_metadata::FujifilmRecipe {
            film_mode: Some(0x600),
            ..Default::default()
        }),
        ..PhotoDetails::default()
    };
    let scan = library.begin_scan(root.id).expect("rescan");
    let mut reread = indexed(&id, identity(10, 1), "a");
    if let IndexOutcome::Indexed {
        extractor_version,
        details: stored,
        ..
    } = &mut reread.outcome
    {
        *extractor_version = 3;
        *stored = Some(Box::new(details.clone()));
    }
    library.record_indexed(scan, &[reread]).expect("re-read");
    assert_eq!(library.photo_details(&id).expect("details"), Some(details));
    let after = library.photo(&id).expect("query").expect("photo");
    assert_eq!(after.culling, before.culling);
    assert_eq!(after.metadata, before.metadata);
    assert_eq!(
        library
            .photo_details(&PhotoId::from_catalog("missing"))
            .expect("none"),
        None
    );

    // A stored document this build cannot read is absent, not an error.
    Connection::open(workspace.catalog())
        .expect("raw")
        .execute(
            "UPDATE photo_metadata SET details_json = '{\"schema\":99}'",
            [],
        )
        .expect("corrupt");
    assert_eq!(library.photo_details(&id).expect("details"), None);
    // An empty extraction stores nothing.
    let mut empty = indexed(&id, identity(10, 1), "a");
    if let IndexOutcome::Indexed { details, .. } = &mut empty.outcome {
        *details = Some(Box::default());
    }
    library.record_indexed(scan, &[empty]).expect("empty");
    let stored: Option<String> = Connection::open(workspace.catalog())
        .expect("raw")
        .query_row("SELECT details_json FROM photo_metadata", [], |row| {
            row.get(0)
        })
        .expect("column");
    assert_eq!(stored, None);
}

fn details_with(descriptive: Descriptive) -> PhotoDetails {
    PhotoDetails {
        embedded: descriptive,
        ..PhotoDetails::default()
    }
}

fn index_with_details(
    library: &mut Library,
    scan: catalog_sqlite::ScanId,
    id: &PhotoId,
    size: u64,
    modified_ns: i64,
    details: PhotoDetails,
) {
    let mut photo = indexed(id, identity(size, modified_ns), id.as_str());
    if let IndexOutcome::Indexed {
        extractor_version,
        details: stored,
        ..
    } = &mut photo.outcome
    {
        *extractor_version = 3;
        *stored = Some(Box::new(details));
    }
    library.record_indexed(scan, &[photo]).expect("index");
}

/// Library v4 (#191, phase 2) backfills each photo's own descriptive
/// metadata from its details and adds an empty edits table; nothing is
/// re-queued and culling is kept.
#[test]
fn a_library_v3_catalog_gains_descriptive_metadata_and_edits() {
    let workspace = Workspace::new("library-v4");
    let raf = workspace.source("a.raf");
    let pef = workspace.source("b.pef");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.root()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let ids: Vec<PhotoId> = library
        .register(scan, &[file(&raf, 10, 1), file(&pef, 20, 2)])
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    let mut sidecar_details = details_with(Descriptive {
        title: Some("Embedded title".into()),
        keywords: vec!["sea".into()],
        ..Descriptive::default()
    });
    sidecar_details.sidecar = Some(photo_metadata::Sidecar {
        file_name: "a.xmp".into(),
        descriptive: Descriptive {
            caption: Some("Sidecar caption".into()),
            ..Descriptive::default()
        },
        ..photo_metadata::Sidecar::default()
    });
    index_with_details(&mut library, scan, &ids[0], 10, 1, sidecar_details);
    library
        .record_indexed(scan, &[indexed(&ids[1], identity(20, 2), "b")])
        .expect("record");
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    library.set_rating(&ids[0..1], 2).expect("rate");
    drop(library);
    Connection::open(workspace.catalog())
        .expect("raw")
        .execute_batch(&format!(
            "{DOWNGRADE_TO_V6}
             DROP TABLE lightroom_links;
             DROP TABLE lightroom_imports;
             DROP TABLE photo_descriptive_edits;
             ALTER TABLE photo_metadata DROP COLUMN descriptive_json;
             UPDATE catalog_components SET version = 3 WHERE component = 'library';"
        ))
        .expect("downgrade");

    let library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    let backups = catalog_backups(&workspace.catalog()).expect("backups");
    assert!(
        backups
            .iter()
            .any(|backup| backup.to_str().unwrap().ends_with("-before-library-v4")),
        "{backups:?}"
    );
    let a = library.photo(&ids[0]).expect("query").expect("a");
    assert_eq!(a.index_state, IndexState::Indexed);
    assert_eq!(a.culling.rating, 2);
    let record = a.descriptive.as_deref().expect("backfilled");
    assert_eq!(record.file().title.as_deref(), Some("Embedded title"));
    assert_eq!(record.file().caption.as_deref(), Some("Sidecar caption"));
    assert!(record.edits().is_empty());
    let b = library.photo(&ids[1]).expect("query").expect("b");
    assert_eq!(b.descriptive, None, "no details, nothing to backfill");
    assert_eq!(library.descriptive_keywords().expect("keywords"), ["sea"]);
}

/// Descriptive edits live in the catalog: they override the file's values,
/// apply to a selection atomically, can be restored for undo, survive a
/// re-index, and feed text and keyword search.
#[test]
fn descriptive_edits_override_survive_reindexing_and_are_searchable() {
    let workspace = Workspace::new("descriptive-edits");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.root()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let files: Vec<SourceFile> = ["harbour.raf", "forest.raf", "plain.raf"]
        .iter()
        .enumerate()
        .map(|(index, name)| file(&workspace.source(name), 1, index as i64))
        .collect();
    let ids: Vec<PhotoId> = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    index_with_details(
        &mut library,
        scan,
        &ids[0],
        1,
        0,
        details_with(Descriptive {
            title: Some("Boats at dawn".into()),
            keywords: vec!["Sea".into(), "boats".into()],
            ..Descriptive::default()
        }),
    );
    index_with_details(
        &mut library,
        scan,
        &ids[1],
        1,
        1,
        details_with(Descriptive {
            caption: Some("Tall pines".into()),
            keywords: vec!["trees".into()],
            ..Descriptive::default()
        }),
    );
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");

    let mut edits = DescriptiveEdits::default();
    edits.set_text(EditField::Title, "Quay");
    let mut forest = DescriptiveEdits::default();
    forest.set_text(EditField::Caption, "");
    library
        .set_descriptive_edits(&[(ids[0].clone(), edits.clone()), (ids[1].clone(), forest)])
        .expect("edit");
    // Keywords are the tree's (#228): "sea" finds the file's "Sea".
    let tree = library.keyword_tree().expect("tree");
    let boats = tree.named("boats")[0];
    library
        .assign_keywords(
            &ids[..1],
            &[
                KeywordTarget::Path(vec!["sea".into()]),
                KeywordTarget::Path(vec!["Harbour".into()]),
            ],
            &[boats],
        )
        .expect("assign");
    let a = library.photo(&ids[0]).expect("query").expect("a");
    let effective = a.effective_descriptive().expect("descriptive");
    assert_eq!(effective.title.as_deref(), Some("Quay"));
    assert_eq!(effective.keywords, ["Harbour", "Sea"]);
    assert_eq!(
        a.descriptive.as_deref().unwrap().file().title.as_deref(),
        Some("Boats at dawn"),
        "the file's own value is kept"
    );
    let b = library.photo(&ids[1]).expect("query").expect("b");
    assert_eq!(b.effective_descriptive().unwrap().caption, None);
    assert_eq!(
        library.descriptive_keywords().expect("keywords"),
        ["boats", "Harbour", "Sea", "trees"],
        "every keyword in the tree, used or not"
    );

    // An unknown photo fails the whole batch.
    assert!(matches!(
        library.set_descriptive_edits(&[
            (ids[2].clone(), edits.clone()),
            (PhotoId::from_catalog("missing"), edits.clone()),
        ]),
        Err(CatalogError::UnknownPhoto(_))
    ));
    assert_eq!(library.photo(&ids[2]).unwrap().unwrap().descriptive, None);

    // Re-indexing rewrites the file's values but keeps the edits.
    let scan = library.begin_scan(root.id).expect("rescan");
    index_with_details(
        &mut library,
        scan,
        &ids[0],
        1,
        0,
        details_with(Descriptive {
            title: Some("Renamed in another app".into()),
            caption: Some("New caption".into()),
            ..Descriptive::default()
        }),
    );
    let a = library.photo(&ids[0]).expect("query").expect("a");
    let effective = a.effective_descriptive().unwrap();
    assert_eq!(effective.title.as_deref(), Some("Quay"));
    assert_eq!(effective.caption.as_deref(), Some("New caption"));

    // Search: text over file name, title, caption and keywords; keywords
    // exactly, ignoring case. `matches` agrees with the catalog.
    let all = library
        .photos_under(&root.path, &PhotoFilter::default())
        .expect("all");
    let names = |filter: PhotoFilter| -> Vec<String> {
        let names: Vec<String> = library
            .photos_under(&root.path, &filter)
            .expect("filter")
            .into_iter()
            .map(|photo| photo.file_name)
            .collect();
        let matched: Vec<String> = all
            .iter()
            .filter(|photo| filter.matches(photo))
            .map(|photo| photo.file_name.clone())
            .collect();
        assert_eq!(names, matched, "{filter:?}");
        names
    };
    let text = |text: &str| PhotoFilter {
        text: text.into(),
        ..PhotoFilter::default()
    };
    assert_eq!(names(text("QUAY")), ["harbour.raf"]);
    assert_eq!(names(text("plain")), ["plain.raf"]);
    assert_eq!(names(text("new caption")), ["harbour.raf"]);
    assert_eq!(names(text(".raf harb")), ["harbour.raf"]);
    assert_eq!(names(text("pines")), Vec::<String>::new(), "edited away");
    assert_eq!(names(text("TREE")), ["forest.raf"]);
    assert_eq!(names(text("  ")).len(), 3);
    let tree = library.keyword_tree().expect("tree");
    let keywords = |keywords: &[&str]| PhotoFilter {
        keywords: keywords
            .iter()
            .map(|keyword| tree.named(keyword)[0])
            .collect(),
        ..PhotoFilter::default()
    };
    assert_eq!(names(keywords(&["harbour"])), ["harbour.raf"]);
    assert_eq!(names(keywords(&["harbour", "SEA"])), ["harbour.raf"]);
    assert_eq!(names(keywords(&["boats"])), Vec::<String>::new());
    assert_eq!(names(keywords(&["harbour", "trees"])), Vec::<String>::new());
    assert_eq!(names(text("harb")), ["harbour.raf"], "text finds keywords");

    // Restoring the empty edits shows the file's values again.
    library
        .set_descriptive_edits(&[(ids[0].clone(), DescriptiveEdits::default())])
        .expect("restore");
    let a = library.photo(&ids[0]).expect("query").expect("a");
    let record = a.descriptive.as_deref().unwrap();
    assert!(record.edits().is_empty());
    assert_eq!(record.effective().title, record.file().title);
    assert_eq!(record.effective().caption, record.file().caption);
    assert_eq!(
        record.effective().keywords,
        ["Harbour", "Sea"],
        "keywords are the tree's, not a descriptive edit"
    );
    let rows: i64 = Connection::open(workspace.catalog())
        .expect("raw")
        .query_row("SELECT COUNT(*) FROM photo_descriptive_edits", [], |row| {
            row.get(0)
        })
        .expect("count");
    assert_eq!(rows, 1, "only the forest photo keeps an edit");
}

#[test]
fn a_new_catalog_needs_no_backup_and_rejects_a_newer_library() {
    let workspace = Workspace::new("fresh");
    Library::open(&workspace.catalog()).expect("create");
    assert!(
        catalog_backups(&workspace.catalog())
            .expect("backups")
            .is_empty()
    );
    Connection::open(workspace.catalog())
        .expect("raw")
        .execute(
            "UPDATE catalog_components SET version = ?1 WHERE component = 'library'",
            [LIBRARY_COMPONENT_VERSION + 1],
        )
        .expect("future");
    assert!(matches!(
        Library::open(&workspace.catalog()),
        Err(CatalogError::NewerSchema {
            component: "library",
            ..
        })
    ));
    assert!(matches!(
        EditCatalog::open(&workspace.catalog()),
        Err(CatalogError::NewerSchema { .. })
    ));
}

#[test]
fn only_the_newest_backups_are_kept() {
    let workspace = Workspace::new("prune");
    let catalog = workspace.catalog();
    for index in 0..RETAINED_BACKUPS + 2 {
        fs::write(
            catalog.with_file_name(format!("catalog.sqlite3.backup-{:013}-before-x-v1", index)),
            b"old",
        )
        .expect("old backup");
    }
    create_develop_v1_catalog(&catalog, &workspace.source("a.raf"));
    Library::open(&catalog).expect("migrate");
    let backups = catalog_backups(&catalog).expect("backups");
    assert_eq!(backups.len(), RETAINED_BACKUPS);
    assert!(
        backups
            .last()
            .unwrap()
            .to_str()
            .unwrap()
            .ends_with("-before-library-v1")
    );
}

/// An unsupported photo records its embedded preview's thumbnail (#282);
/// without one, the thumbnail it had stays.
#[test]
fn an_unsupported_photo_keeps_a_thumbnail() {
    let workspace = Workspace::new("unsupported-thumbnail");
    let scan_nef = workspace.source("scans/roll.nef");
    let sigma = workspace.source("scans/dp1.x3f");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.root()).expect("root");
    let unsupported = |id: &PhotoId, identity, thumbnail| IndexedPhoto {
        id: id.clone(),
        identity,
        fingerprint: Some("fp".to_owned()),
        outcome: IndexOutcome::Unsupported {
            message: "a film scan".to_owned(),
            thumbnail,
        },
    };

    let scan = library.begin_scan(root.id).expect("scan");
    let registered = library
        .register(scan, &[file(&scan_nef, 10, 1), file(&sigma, 20, 2)])
        .expect("register");
    let ids: Vec<PhotoId> = registered.iter().map(|r| r.photo.id.clone()).collect();
    library
        .record_indexed(
            scan,
            &[
                unsupported(&ids[0], identity(10, 1), Some(thumbnail("roll", "fp"))),
                indexed(&ids[1], identity(20, 2), "dp1"),
            ],
        )
        .expect("record");
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    // The second, as if read again by a decoder that refuses it and finds
    // no preview.
    let scan = library.begin_scan(root.id).expect("scan 2");
    library
        .register(scan, &[file(&scan_nef, 10, 1), file(&sigma, 21, 2)])
        .expect("register 2");
    library
        .record_indexed(scan, &[unsupported(&ids[1], identity(21, 2), None)])
        .expect("record 2");
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish 2");

    let photos = library
        .photos_under(&root.path, &PhotoFilter::default())
        .expect("photos");
    let by_id = |id: &PhotoId| photos.iter().find(|photo| &photo.id == id).unwrap();
    assert_eq!(by_id(&ids[0]).index_state, IndexState::Unsupported);
    assert_eq!(
        by_id(&ids[0])
            .thumbnail
            .as_ref()
            .map(|entry| entry.cache_key.as_str()),
        Some("roll")
    );
    assert_eq!(by_id(&ids[1]).index_state, IndexState::Unsupported);
    assert_eq!(
        by_id(&ids[1])
            .thumbnail
            .as_ref()
            .map(|entry| entry.cache_key.as_str()),
        Some("dp1"),
        "kept"
    );
}

#[test]
fn scans_register_index_and_reconcile_incrementally() {
    let workspace = Workspace::new("scan");
    let a = workspace.source("2024/a.raf");
    let b = workspace.source("2024/b.pef");
    let c = workspace.source("2024/sub/c.raf");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.root()).expect("root");

    let scan = library.begin_scan(root.id).expect("scan");
    let first = library
        .register(scan, &[file(&a, 10, 1), file(&b, 20, 2), file(&c, 30, 3)])
        .expect("register");
    assert!(first.iter().all(|registered| registered.needs_index));
    let ids: Vec<PhotoId> = first.iter().map(|r| r.photo.id.clone()).collect();
    let updated = library
        .record_indexed(
            scan,
            &[
                indexed(&ids[0], identity(10, 1), "a"),
                IndexedPhoto {
                    id: ids[1].clone(),
                    identity: identity(20, 2),
                    fingerprint: None,
                    outcome: IndexOutcome::Unsupported {
                        message: "camera not supported".to_owned(),
                        thumbnail: None,
                    },
                },
                // A stale result for an older version of c is dropped.
                indexed(&ids[2], identity(31, 3), "stale"),
            ],
        )
        .expect("record");
    assert_eq!(updated.len(), 2);
    library
        .record_indexed(scan, &[indexed(&ids[2], identity(30, 3), "c")])
        .expect("record c");
    assert!(
        library
            .finish_scan(scan, ScanOutcome::Completed)
            .expect("finish")
            .is_empty()
    );

    let photos = library
        .photos_under(&root.path, &PhotoFilter::default())
        .expect("photos");
    let names: Vec<&str> = photos.iter().map(|p| p.file_name.as_str()).collect();
    assert_eq!(names, ["a.raf", "b.pef", "c.raf"]);
    assert_eq!(photos[0].index_state, IndexState::Indexed);
    assert_eq!(photos[0].metadata.as_ref().unwrap(), &metadata(1));
    assert_eq!(
        photos[0].thumbnail.as_ref().unwrap(),
        &thumbnail("a", "fp-a")
    );
    assert_eq!(photos[1].index_state, IndexState::Unsupported);
    assert_eq!(
        photos[1].index_message.as_deref(),
        Some("camera not supported")
    );
    assert_eq!(photos[2].thumbnail.as_ref().unwrap().cache_key, "c");

    // Edits attach to the same photo the scan found.
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    assert_eq!(edits.photo_for_source(&a).expect("photo"), ids[0]);
    edits
        .save(&ids[0], &exposure_document(&[0.5]))
        .expect("save");

    // Second scan: a unchanged, b unchanged (unsupported is not retried),
    // c modified, d new, and nothing deleted yet.
    let d = workspace.source("2024/d.raf");
    let scan = library.begin_scan(root.id).expect("scan 2");
    let second = library
        .register(
            scan,
            &[
                file(&a, 10, 1),
                file(&b, 20, 2),
                file(&c, 35, 9),
                file(&d, 40, 4),
            ],
        )
        .expect("register 2");
    let needs: Vec<bool> = second.iter().map(|r| r.needs_index).collect();
    assert_eq!(needs, [false, false, true, true]);
    assert_eq!(second[0].photo.id, ids[0]);
    assert_eq!(second[2].photo.id, ids[2], "a changed file keeps its id");
    assert_eq!(second[2].photo.index_state, IndexState::Pending);
    assert!(
        second[2].photo.thumbnail.is_some(),
        "the previous thumbnail stays until replaced"
    );
    assert!(second[0].photo.has_develop_state);

    // Cancelled: nothing goes missing and d stays pending for next time.
    assert!(
        library
            .finish_scan(scan, ScanOutcome::Cancelled)
            .expect("cancel")
            .is_empty()
    );

    // Third scan sees only a, c, d: b is missing but keeps everything.
    library
        .set_rating(std::slice::from_ref(&ids[1]), 4)
        .expect("rate");
    let scan = library.begin_scan(root.id).expect("scan 3");
    let third = library
        .register(scan, &[file(&a, 10, 1), file(&c, 35, 9), file(&d, 40, 4)])
        .expect("register 3");
    assert_eq!(
        third.iter().map(|r| r.needs_index).collect::<Vec<_>>(),
        [false, true, true],
        "pending photos from the cancelled scan resume"
    );
    let missing = library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish 3");
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].id, ids[1]);
    assert_eq!(missing[0].availability, Availability::Missing);
    assert!(missing[0].missing_when_scanned);
    assert_eq!(missing[0].culling.rating, 4);

    // b reappears: same id, online again.
    let scan = library.begin_scan(root.id).expect("scan 4");
    let back = library
        .register(scan, &[file(&b, 20, 2)])
        .expect("register 4");
    assert_eq!(back[0].photo.id, ids[1]);
    assert_eq!(back[0].photo.availability, Availability::Online);
    let summary = library.scan_summary(scan).expect("summary");
    assert_eq!(summary.0.discovered, 1);

    // The root folder disappearing from its (present) volume makes
    // everything under it missing, and nothing outside it.
    let outside = workspace.0.join("other/x.raf");
    fs::create_dir_all(outside.parent().unwrap()).unwrap();
    fs::write(&outside, b"raw").unwrap();
    let other = library.open_root(outside.parent().unwrap()).expect("other");
    let scan_other = library.begin_scan(other.id).expect("scan other");
    library
        .register(scan_other, &[file(&outside, 1, 1)])
        .expect("register other");
    library
        .finish_scan(scan_other, ScanOutcome::Completed)
        .expect("finish other");
    let gone = library
        .finish_scan(scan, ScanOutcome::FolderMissing)
        .expect("folder missing");
    assert_eq!(gone.len(), 4);
    assert!(
        gone.iter()
            .all(|photo| photo.availability == Availability::Missing)
    );
    let other_photos = library
        .photos_under(&other.path, &PhotoFilter::default())
        .expect("other photos");
    assert_eq!(other_photos[0].availability, Availability::Online);
}

#[test]
fn recent_roots_are_most_recent_first() {
    let workspace = Workspace::new("recent");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let first = workspace.0.join("one");
    let second = workspace.0.join("two");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    let one = library.open_root(&first).expect("one");
    std::thread::sleep(std::time::Duration::from_millis(5));
    library.open_root(&second).expect("two");
    std::thread::sleep(std::time::Duration::from_millis(5));
    let again = library.open_root(&first).expect("one again");
    assert_eq!(again.id, one.id);
    let recent = library.recent_roots(10).expect("recent");
    assert_eq!(
        recent.iter().map(|r| r.path.clone()).collect::<Vec<_>>(),
        [first, second]
    );
    // An unreachable root (unmounted volume) is kept as given.
    let missing = Path::new("/Volumes/lysarkiv-missing-volume/photos");
    assert_eq!(library.open_root(missing).expect("missing").path, missing);
}

#[test]
fn culling_filters_run_in_the_catalog() {
    let workspace = Workspace::new("filters");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.root()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let files: Vec<SourceFile> = (0..6)
        .map(|index| file(&workspace.source(&format!("{index}.raf")), 1, index))
        .collect();
    let ids: Vec<PhotoId> = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|r| r.photo.id)
        .collect();
    library.set_flag(&ids[0..2], Flag::Picked).expect("pick");
    library
        .set_flag(&ids[2..3], Flag::Rejected)
        .expect("reject");
    library.set_rating(&ids[1..2], 5).expect("rate");
    library.set_rating(&ids[3..4], 3).expect("rate");
    library
        .set_color_label(&ids[3..5], ColorLabel::Green)
        .expect("label");
    library
        .set_color_label(&ids[4..5], ColorLabel::None)
        .expect("clear label");
    assert!(matches!(
        library.set_rating(&ids[0..1], 6),
        Err(CatalogError::InvalidValue(_))
    ));
    assert!(matches!(
        library.set_flag(&[PhotoId::from_catalog("missing")], Flag::Picked),
        Err(CatalogError::UnknownPhoto(_))
    ));

    let all = library
        .photos_under(&root.path, &PhotoFilter::default())
        .expect("all");
    let names = |filter: PhotoFilter| -> Vec<String> {
        let names: Vec<String> = library
            .photos_under(&root.path, &filter)
            .expect("filter")
            .into_iter()
            .map(|photo| photo.file_name)
            .collect();
        // The in-memory check the Library grid uses agrees with the SQL.
        let matched: Vec<String> = all
            .iter()
            .filter(|photo| filter.matches(photo))
            .map(|photo| photo.file_name.clone())
            .collect();
        assert_eq!(matched, names, "{filter:?}");
        names
    };
    assert_eq!(names(PhotoFilter::default()).len(), 6);
    assert!(PhotoFilter::default().is_empty());
    assert_eq!(
        names(PhotoFilter {
            flags: vec![Flag::Rejected, Flag::Picked],
            min_rating: 5,
            color_labels: vec![ColorLabel::None],
            ..PhotoFilter::default()
        }),
        ["1.raf"]
    );
    assert_eq!(
        names(PhotoFilter {
            flags: vec![Flag::Picked],
            ..PhotoFilter::default()
        }),
        ["0.raf", "1.raf"]
    );
    assert_eq!(
        names(PhotoFilter {
            flags: vec![Flag::Picked, Flag::Unflagged],
            min_rating: 3,
            ..PhotoFilter::default()
        }),
        ["1.raf", "3.raf"]
    );
    assert_eq!(
        names(PhotoFilter {
            color_labels: vec![ColorLabel::Green],
            ..PhotoFilter::default()
        }),
        ["3.raf"]
    );
    assert_eq!(
        names(PhotoFilter {
            unreviewed_only: true,
            ..PhotoFilter::default()
        }),
        ["5.raf"],
        "a cleared label still counts as reviewed"
    );
    assert_eq!(
        names(PhotoFilter {
            availability: Some(Availability::Offline),
            ..PhotoFilter::default()
        }),
        Vec::<String>::new()
    );
    let photo = library.photo(&ids[3]).expect("photo").expect("exists");
    assert_eq!(photo.culling.rating, 3);
    assert_eq!(photo.culling.color_label, ColorLabel::Green);
    assert_eq!(photo.culling.flag, Flag::Unflagged);
    assert!(photo.culling.reviewed);
}

#[test]
fn photos_reads_many_ids_in_their_order_once_each() {
    let workspace = Workspace::new("photos-by-id");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.root()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let files: Vec<SourceFile> = (0..1_200)
        .map(|index| file(&workspace.source(&format!("{index:04}.pef")), 1, index))
        .collect();
    let ids: Vec<PhotoId> = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|r| r.photo.id)
        .collect();
    // Backwards, with an unknown id and a repeat, over more than one batch.
    let mut asked: Vec<PhotoId> = ids.iter().rev().cloned().collect();
    asked.insert(600, PhotoId::from_catalog("unknown"));
    asked.push(ids[0].clone());
    let read: Vec<PhotoId> = library
        .photos(&asked)
        .expect("photos")
        .into_iter()
        .map(|photo| photo.id)
        .collect();
    let expected: Vec<PhotoId> = ids.iter().rev().cloned().collect();
    assert_eq!(read, expected);
    for (photo, id) in library.photos(&ids[..3]).expect("photos").iter().zip(&ids) {
        assert_eq!(Some(photo), library.photo(id).expect("photo").as_ref());
    }
}

#[test]
fn restoring_culling_undoes_a_batch_including_the_review_state() {
    let workspace = Workspace::new("restore-culling");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.root()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let files: Vec<SourceFile> = (0..3)
        .map(|index| file(&workspace.source(&format!("{index}.pef")), 1, index))
        .collect();
    let ids: Vec<PhotoId> = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|r| r.photo.id)
        .collect();
    library.set_rating(&ids[1..2], 2).expect("rate");
    let before: Vec<(PhotoId, Culling)> = library
        .photos(&ids)
        .expect("photos")
        .into_iter()
        .map(|photo| (photo.id, photo.culling))
        .collect();
    assert!(!before[0].1.reviewed && before[1].1.reviewed);

    library.set_flag(&ids, Flag::Rejected).expect("reject all");
    library.restore_culling(&before).expect("undo");
    let undone: Vec<Culling> = library
        .photos(&ids)
        .expect("photos")
        .into_iter()
        .map(|photo| photo.culling)
        .collect();
    assert_eq!(
        undone,
        before.iter().map(|(_, c)| *c).collect::<Vec<_>>(),
        "flags, ratings and the review state are back"
    );
    let unreviewed = PhotoFilter {
        unreviewed_only: true,
        ..PhotoFilter::default()
    };
    assert_eq!(
        library
            .photos_under(&root.path, &unreviewed)
            .expect("filter")
            .len(),
        2,
        "undoing a first decision makes a photo unreviewed again"
    );

    let picked = Culling {
        flag: Flag::Picked,
        rating: 5,
        color_label: ColorLabel::Blue,
        reviewed: true,
    };
    library
        .restore_culling(&[(ids[2].clone(), picked)])
        .expect("redo");
    drop(library);
    let reopened = Library::open(&workspace.catalog()).expect("reopen");
    assert_eq!(
        reopened
            .photo(&ids[2])
            .expect("photo")
            .expect("exists")
            .culling,
        picked,
        "persists across reopening"
    );

    let mut library = reopened;
    let invalid = Culling {
        rating: 6,
        ..picked
    };
    assert!(matches!(
        library.restore_culling(&[(ids[0].clone(), invalid)]),
        Err(CatalogError::InvalidValue(_))
    ));
    assert!(matches!(
        library.restore_culling(&[
            (ids[0].clone(), picked),
            (PhotoId::from_catalog("missing"), picked)
        ]),
        Err(CatalogError::UnknownPhoto(_))
    ));
    assert_eq!(
        library
            .photo(&ids[0])
            .expect("photo")
            .expect("exists")
            .culling,
        before[0].1,
        "a failed batch changes nothing"
    );
}

#[test]
fn legacy_catalogs_still_migrate_through_both_components() {
    let workspace = Workspace::new("legacy");
    let catalog = workspace.catalog();
    let connection = Connection::open(&catalog).expect("legacy");
    connection
        .execute_batch(
            "CREATE TABLE assets (
                 id TEXT PRIMARY KEY, source_path TEXT NOT NULL UNIQUE,
                 synthetic INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE edit_state (
                 asset_id TEXT PRIMARY KEY REFERENCES assets(id),
                 exposure_ev REAL NOT NULL, updated_unix_ms INTEGER NOT NULL
             ) WITHOUT ROWID;
             INSERT INTO assets VALUES ('legacy-id', '/old/root/x.pef', 0);
             INSERT INTO edit_state VALUES ('legacy-id', 0.75, 1);",
        )
        .expect("spike schema");
    drop(connection);
    let library = Library::open(&catalog).expect("migrate");
    let photo = library
        .photo(&PhotoId::from_catalog("legacy-id"))
        .expect("query")
        .expect("imported");
    assert_eq!(photo.format, "pef");
    assert!(photo.has_develop_state);
    let backups = catalog_backups(&catalog).expect("backups");
    assert_eq!(backups.len(), 1);
    assert!(backups[0].to_str().unwrap().ends_with("-before-develop-v1"));
}

/// The indexer and the editor (or two scans) may open a catalog that does
/// not exist yet at the same moment: every opener succeeds, the schema is
/// created once, and a just-created catalog is not backed up.
#[test]
fn concurrent_first_opens_of_a_new_catalog_all_succeed() {
    for _ in 0..40 {
        let workspace = Workspace::new("first-open");
        let catalog = workspace.catalog();
        let root = workspace.root();
        let openers: Vec<_> = (0..4)
            .map(|index| {
                let catalog = catalog.clone();
                let root = root.clone();
                std::thread::spawn(move || -> Result<(), CatalogError> {
                    if index % 2 == 0 {
                        let mut library = Library::open(&catalog)?;
                        let root = library.open_root(&root)?;
                        library.begin_scan(root.id)?;
                    } else {
                        EditCatalog::open(&catalog)?;
                    }
                    Ok(())
                })
            })
            .collect();
        for opener in openers {
            opener.join().expect("opener thread").expect("open");
        }
        assert!(catalog_backups(&catalog).expect("backups").is_empty());
        assert_eq!(
            Library::open(&catalog)
                .expect("reopen")
                .library_component_version()
                .expect("version"),
            LIBRARY_COMPONENT_VERSION
        );
    }
}

/// Writers on separate connections wait for each other instead of failing
/// with "database is locked" when one commits between another's read and
/// write.
#[test]
fn concurrent_scans_on_separate_connections_do_not_fail_busy() {
    let workspace = Workspace::new("writers");
    let catalog = workspace.catalog();
    let root = workspace.root();
    Library::open(&catalog).expect("create");
    let writers: Vec<_> = (0..3)
        .map(|writer| {
            let catalog = catalog.clone();
            let root = root.clone();
            std::thread::spawn(move || -> Result<(), CatalogError> {
                let mut library = Library::open(&catalog)?;
                let root_row = library.open_root(&root)?;
                for round in 0..60_i64 {
                    let scan = library.begin_scan(root_row.id)?;
                    let path = root.join(format!("w{writer}-{round}.raf"));
                    library.register(scan, &[file(&path, 10, round)])?;
                    library.finish_scan(scan, ScanOutcome::Cancelled)?;
                }
                Ok(())
            })
        })
        .collect();
    for writer in writers {
        writer.join().expect("writer thread").expect("writes");
    }
}
