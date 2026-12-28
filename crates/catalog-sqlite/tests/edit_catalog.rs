use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{CatalogError, DEVELOP_COMPONENT_VERSION, EditCatalog};
use develop_settings::{
    Adjustments, ControlId, ControlSpec, CropRect, DevelopSettings, EditDocument, Geometry,
    ProcessVersion, Section, SettingsTransfer, control,
};
use rusqlite::{Connection, params};

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-sqlite-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        Self(path)
    }

    fn catalog(&self) -> PathBuf {
        self.0.join("catalog.sqlite3")
    }

    fn source(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, b"raw").expect("source");
        path
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn exposure() -> &'static ControlSpec {
    control(ControlId::EXPOSURE.as_str()).expect("exposure")
}

#[test]
fn check_catalog_is_read_only_and_refuses_newer_and_unrelated_databases() {
    let workspace = Workspace::new("preflight");
    let path = workspace.catalog();
    drop(EditCatalog::open(&path).unwrap());
    catalog_sqlite::check_catalog(&path).unwrap();
    // The current library schema keys develop state by version (v17).
    let library = workspace.0.join("library.sqlite3");
    drop(catalog_sqlite::Library::open(&library).unwrap());
    catalog_sqlite::check_catalog(&library).unwrap();
    // Catalog-like tables without either key are still refused.
    let lookalike = workspace.0.join("lookalike.sqlite3");
    Connection::open(&lookalike)
        .unwrap()
        .execute_batch(
            "CREATE TABLE photos (id TEXT, source_path TEXT);
             CREATE TABLE develop_state (settings_json TEXT);",
        )
        .unwrap();
    assert!(catalog_sqlite::check_catalog(&lookalike).is_err());
    let connection = Connection::open(&path).unwrap();
    connection.execute_batch("PRAGMA journal_mode=DELETE; UPDATE catalog_components SET version=999 WHERE component='library';").unwrap();
    drop(connection);
    let before = fs::read(&path).unwrap();
    assert!(matches!(
        catalog_sqlite::check_catalog(&path),
        Err(CatalogError::NewerSchema { found: 999, .. })
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    let unrelated = workspace.0.join("other.sqlite3");
    Connection::open(&unrelated)
        .unwrap()
        .execute_batch("CREATE TABLE notes (body TEXT)")
        .unwrap();
    let before = fs::read(&unrelated).unwrap();
    assert!(catalog_sqlite::check_catalog(&unrelated).is_err());
    assert_eq!(fs::read(&unrelated).unwrap(), before);
    let missing = workspace.0.join("missing.sqlite3");
    assert!(catalog_sqlite::check_catalog(&missing).is_err());
    assert!(!missing.exists());
}

fn drag(document: &mut EditDocument, values: &[f32]) {
    for value in values {
        document.preview(exposure(), *value).expect("preview");
    }
    assert!(document.commit_control(exposure()));
}

fn history_rows(path: &Path) -> i64 {
    Connection::open(path)
        .expect("open")
        .query_row("SELECT COUNT(*) FROM develop_history", [], |row| row.get(0))
        .expect("count")
}

#[test]
fn photo_identity_is_stable_per_canonical_source() {
    let workspace = Workspace::new("identity");
    let first = workspace.source("a.pef");
    let second = workspace.source("b.pef");
    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    let id = catalog.photo_for_source(&first).expect("photo");
    let relative = first.parent().expect("parent").join(".").join("a.pef");
    assert_eq!(catalog.photo_for_source(&relative).expect("same"), id);
    assert_ne!(catalog.photo_for_source(&second).expect("other"), id);
    drop(catalog);
    let mut reopened = EditCatalog::open(&workspace.catalog()).expect("reopen");
    assert_eq!(reopened.photo_for_source(&first).expect("reopened"), id);
    assert!(
        reopened
            .photo_for_source(&workspace.0.join("missing.pef"))
            .is_err()
    );
}

#[test]
fn unedited_photo_loads_neutral_latest_settings() {
    let workspace = Workspace::new("neutral");
    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    let photo = catalog
        .photo_for_source(&workspace.source("a.pef"))
        .expect("photo");
    let document = catalog.load(&photo).expect("load");
    assert_eq!(document.committed(), &DevelopSettings::default());
    assert!(document.history().is_empty());
}

#[test]
fn history_survives_a_catalog_reopen_with_cursor_and_exact_settings() {
    let workspace = Workspace::new("reopen");
    let source = workspace.source("a.pef");
    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    let photo = catalog.photo_for_source(&source).expect("photo");
    let mut document = catalog.load(&photo).expect("load");
    drag(&mut document, &[0.3, 0.8, 1.25]);
    catalog.save(&photo, &document).expect("save drag");
    assert!(document.reset_control(exposure()));
    catalog.save(&photo, &document).expect("save reset");
    drag(&mut document, &[-2.5]);
    catalog.save(&photo, &document).expect("save second drag");
    assert!(document.undo());
    catalog.save(&photo, &document).expect("save undo");
    // Uncommitted previews are not persisted.
    document.preview(exposure(), 4.0).expect("preview");
    catalog.save(&photo, &document).expect("save with preview");
    drop(catalog);

    let catalog = EditCatalog::open(&workspace.catalog()).expect("reopen");
    let mut restored = catalog.load(&photo).expect("load");
    assert_eq!(restored.committed(), document.committed());
    assert_eq!(restored.live(), document.committed());
    assert_eq!(restored.history(), document.history());
    assert_eq!(restored.history().len(), 3);
    assert_eq!(restored.history().cursor(), 2);
    assert_eq!(restored.history().undo_label(), Some("Reset Exposure"));
    assert_eq!(restored.history().redo_label(), Some("Exposure"));

    assert!(restored.redo());
    assert_eq!(restored.committed().adjustments.light.exposure_ev, -2.5);
    assert!(restored.undo());
    assert!(restored.undo());
    assert_eq!(restored.committed().adjustments.light.exposure_ev, 1.25);
    assert!(restored.undo());
    assert_eq!(restored.committed(), &DevelopSettings::default());
}

#[test]
fn a_new_edit_after_undo_drops_the_persisted_redo_branch() {
    let workspace = Workspace::new("redo-branch");
    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    let photo = catalog
        .photo_for_source(&workspace.source("a.pef"))
        .expect("photo");
    let mut document = catalog.load(&photo).expect("load");
    drag(&mut document, &[1.0]);
    drag(&mut document, &[2.0]);
    drag(&mut document, &[3.0]);
    catalog.save(&photo, &document).expect("save");
    document.undo();
    document.undo();
    catalog.save(&photo, &document).expect("save undo");
    assert_eq!(history_rows(&workspace.catalog()), 3);
    drag(&mut document, &[-1.0]);
    catalog.save(&photo, &document).expect("save new branch");
    assert_eq!(history_rows(&workspace.catalog()), 2);

    let restored = catalog.load(&photo).expect("load");
    assert!(!restored.history().can_redo());
    let seqs: Vec<_> = restored
        .history()
        .entries()
        .map(|entry| entry.seq)
        .collect();
    assert_eq!(seqs, [1, 4]);
}

#[test]
fn persisted_history_is_bounded() {
    let workspace = Workspace::new("bounded");
    let mut catalog = EditCatalog::open(&workspace.catalog())
        .expect("open")
        .with_history_capacity(3);
    let photo = catalog
        .photo_for_source(&workspace.source("a.pef"))
        .expect("photo");
    let mut document = catalog.load(&photo).expect("load");
    for step in 1..=6 {
        drag(&mut document, &[step as f32 * 0.5]);
        catalog.save(&photo, &document).expect("save");
    }
    assert_eq!(history_rows(&workspace.catalog()), 3);
    let restored = catalog.load(&photo).expect("load");
    assert_eq!(restored.history().len(), 3);
    assert_eq!(restored.committed().adjustments.light.exposure_ev, 3.0);
}

#[test]
fn batch_saves_are_atomic_across_photos() {
    let workspace = Workspace::new("batch");
    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    let first = catalog
        .photo_for_source(&workspace.source("a.pef"))
        .expect("a");
    let second = catalog
        .photo_for_source(&workspace.source("b.pef"))
        .expect("b");
    let mut pasted = develop_settings::Adjustments::default();
    exposure().set(&mut pasted, 1.5).expect("set");
    let mut documents = [EditDocument::default(), EditDocument::default()];
    for document in &mut documents {
        assert!(document.apply_adjustments(pasted.clone(), "Paste Settings"));
    }
    catalog
        .save_batch(&[(&first, &documents[0]), (&second, &documents[1])])
        .expect("batch");
    for photo in [&first, &second] {
        let restored = catalog.load(photo).expect("load");
        assert_eq!(restored.history().len(), 1, "one step per photo");
        assert_eq!(restored.committed().adjustments, pasted);
    }

    let mut unknown_catalog = EditCatalog::open(&workspace.0.join("other.sqlite3")).expect("other");
    let foreign = unknown_catalog
        .photo_for_source(&workspace.source("c.pef"))
        .expect("foreign");
    let mut third = documents[0].clone();
    third.reset_control(exposure());
    let failed = catalog.save_batch(&[(&first, &third), (&foreign, &documents[1])]);
    assert!(matches!(failed, Err(CatalogError::UnknownPhoto(_))));
    assert_eq!(
        catalog.load(&first).expect("load").history().len(),
        1,
        "the failed batch stored nothing"
    );
}

#[test]
fn a_paste_onto_fifty_photos_is_one_group_step_that_persists() {
    let workspace = Workspace::new("group");
    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    let photos: Vec<_> = (0..50)
        .map(|index| {
            catalog
                .photo_for_source(&workspace.source(&format!("p{index}.pef")))
                .expect("photo")
        })
        .collect();
    // One photo already has a look under an older process; one already
    // matches the paste and records nothing.
    let mut v1 = EditDocument::new(
        DevelopSettings {
            process_version: ProcessVersion::V1,
            adjustments: Default::default(),
            ..DevelopSettings::default()
        },
        Default::default(),
    );
    drag(&mut v1, &[-1.0]);
    catalog.save(&photos[0], &v1).expect("save v1");
    let mut matching = EditDocument::default();
    drag(&mut matching, &[2.0]);
    catalog.save(&photos[1], &matching).expect("save match");

    let mut source = Adjustments::default();
    exposure().set(&mut source, 2.0).expect("set");
    source.geometry.quarter_turns = 1;
    let transfer = SettingsTransfer::new(source, [Section::Light]);
    let members = catalog
        .apply_group(&photos, |document| {
            document.paste(&transfer, "Paste Settings")
        })
        .expect("paste");
    assert_eq!(members.len(), 49, "the matching photo records nothing");
    drop(catalog);

    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("reopen");
    let first = catalog.load(&photos[0]).expect("load");
    assert_eq!(first.committed().process_version, ProcessVersion::V1);
    assert_eq!(first.committed().adjustments.light.exposure_ev, 2.0);
    assert!(
        first.committed().adjustments.geometry.is_default(),
        "unchosen sections are kept"
    );
    for photo in &photos[2..] {
        let document = catalog.load(photo).expect("load");
        assert_eq!(document.history().len(), 1);
        assert_eq!(document.history().undo_label(), Some("Paste Settings"));
        assert_eq!(document.committed().process_version, ProcessVersion::LATEST);
    }

    // Photo 2 is edited after the paste: the group undo leaves it alone.
    let mut edited = catalog.load(&photos[2]).expect("load");
    drag(&mut edited, &[3.0]);
    catalog.save(&photos[2], &edited).expect("save");
    let undone = catalog.undo_group(&members).expect("undo");
    assert_eq!(undone.len(), 48);
    assert!(!undone.contains(&photos[2]));
    assert_eq!(
        catalog
            .load(&photos[0])
            .expect("load")
            .committed()
            .adjustments
            .light
            .exposure_ev,
        -1.0
    );
    for photo in &photos[3..] {
        assert_eq!(
            catalog.load(photo).expect("load").committed(),
            &DevelopSettings::default()
        );
    }
    assert_eq!(
        catalog
            .load(&photos[2])
            .expect("load")
            .committed()
            .adjustments
            .light
            .exposure_ev,
        3.0
    );
    assert_eq!(catalog.redo_group(&members).expect("redo").len(), 48);
    assert_eq!(
        catalog
            .load(&photos[49])
            .expect("load")
            .committed()
            .adjustments
            .light
            .exposure_ev,
        2.0
    );
}

#[test]
fn a_group_step_with_an_unknown_photo_changes_nothing() {
    let workspace = Workspace::new("group-atomic");
    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    let known = catalog
        .photo_for_source(&workspace.source("a.pef"))
        .expect("a");
    let unknown = catalog_sqlite::PhotoId::from_catalog("not-a-photo");
    let mut source = Adjustments::default();
    exposure().set(&mut source, 1.0).expect("set");
    let transfer = SettingsTransfer::new(source, [Section::Light]);
    let failed = catalog.apply_group(&[known.clone(), unknown], |document| {
        document.paste(&transfer, "Paste Settings")
    });
    assert!(matches!(failed, Err(CatalogError::UnknownPhoto(_))));
    assert!(catalog.load(&known).expect("load").history().is_empty());
}

#[test]
fn crop_and_straighten_round_trip_through_the_catalog() {
    let workspace = Workspace::new("geometry");
    let source = workspace.source("a.raf");
    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    let photo = catalog.photo_for_source(&source).expect("photo");
    let mut document = catalog.load(&photo).expect("load");
    // A crop tool session (several previews, one step), then a quarter turn.
    for angle in [1.0, 2.5, -3.25] {
        document
            .preview_geometry(Geometry {
                crop: Some(CropRect::new(0.1, 0.2, 0.55, 0.6)),
                straighten_degrees: angle,
                ..Geometry::default()
            })
            .expect("preview");
    }
    assert!(document.commit("Crop"));
    assert!(document.rotate(true));
    catalog.save(&photo, &document).expect("save");
    drop(catalog);

    let catalog = EditCatalog::open(&workspace.catalog()).expect("reopen");
    let mut restored = catalog.load(&photo).expect("load");
    // The quarter turn carries the crop round with the frame.
    let expected = Geometry {
        crop: Some(CropRect::new(0.2, 0.1, 0.6, 0.55)),
        straighten_degrees: -3.25,
        quarter_turns: 1,
        flip_horizontal: false,
        ..Geometry::default()
    };
    let near = |a: f32, b: f32| (a - b).abs() < 1e-6;
    let geometry = restored.committed().adjustments.geometry;
    assert_eq!(geometry, document.committed().adjustments.geometry);
    let (crop, wanted) = (geometry.crop.expect("crop"), expected.crop.expect("crop"));
    assert!(
        near(crop.x, wanted.x)
            && near(crop.y, wanted.y)
            && near(crop.width, wanted.width)
            && near(crop.height, wanted.height),
        "{geometry:?}"
    );
    assert_eq!(
        (
            geometry.straighten_degrees,
            geometry.quarter_turns,
            geometry.flip_horizontal
        ),
        (
            expected.straighten_degrees,
            expected.quarter_turns,
            expected.flip_horizontal
        )
    );
    assert_eq!(restored.history(), document.history());
    assert_eq!(restored.history().undo_label(), Some("Rotate Right"));
    assert!(restored.undo());
    assert_eq!(restored.committed().adjustments.geometry.quarter_turns, 0);
    assert!(restored.undo());
    // No crop is the default (the in-camera aspect, if any), not a full frame.
    assert_eq!(
        restored.committed().adjustments.geometry,
        Geometry::default()
    );
    assert_eq!(restored.committed().adjustments.geometry.crop, None);

    let stored: (String, i64) = Connection::open(workspace.catalog())
        .expect("open")
        .query_row(
            "SELECT settings_json, schema_version FROM develop_state",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("state");
    assert_eq!(
        stored.1,
        i64::from(develop_settings::SETTINGS_SCHEMA_VERSION)
    );
    assert!(
        stored.0.contains(r#""straighten_degrees":-3.25"#),
        "{}",
        stored.0
    );
}

/// The Library frames thumbnails from committed settings alone (#87):
/// edited photos only, without a live preview.
#[test]
fn committed_settings_read_edited_photos_only() {
    let workspace = Workspace::new("committed");
    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    let edited = catalog
        .photo_for_source(&workspace.source("a.raf"))
        .expect("a");
    let unedited = catalog
        .photo_for_source(&workspace.source("b.raf"))
        .expect("b");
    let mut document = catalog.load(&edited).expect("load");
    assert!(document.rotate(true));
    document
        .preview_geometry(Geometry {
            crop: Some(CropRect::new(0.0, 0.0, 0.5, 0.5)),
            ..document.committed().adjustments.geometry
        })
        .expect("preview");
    catalog.save(&edited, &document).expect("save");

    let settings = catalog
        .committed_settings(&[edited.clone(), unedited.clone()])
        .expect("read");
    assert_eq!(settings.len(), 1);
    let geometry = settings[&edited].adjustments.geometry;
    assert_eq!((geometry.quarter_turns, geometry.crop), (1, None));
}

/// The earlier catalog/preview experiment's persisted shape at its schema
/// version 4: `assets` plus the single `edit_state.exposure_ev` column.
fn create_legacy_v4_catalog(path: &Path, source: &Path) {
    let connection = Connection::open(path).expect("legacy");
    connection
        .execute_batch(
            "CREATE TABLE scan_runs (
                 id INTEGER PRIMARY KEY,
                 root_path TEXT NOT NULL,
                 started_unix_ms INTEGER NOT NULL,
                 completed_unix_ms INTEGER
             );
             CREATE TABLE assets (
                 id TEXT PRIMARY KEY,
                 source_path TEXT NOT NULL UNIQUE,
                 file_name TEXT NOT NULL,
                 extension TEXT NOT NULL,
                 byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
                 modified_ns INTEGER NOT NULL CHECK (modified_ns >= 0),
                 source_hash TEXT NOT NULL,
                 width INTEGER NOT NULL CHECK (width > 0),
                 height INTEGER NOT NULL CHECK (height > 0),
                 make TEXT,
                 model TEXT,
                 rating INTEGER NOT NULL DEFAULT 0 CHECK (rating BETWEEN 0 AND 5),
                 flag INTEGER NOT NULL DEFAULT 0 CHECK (flag BETWEEN -1 AND 1),
                 available INTEGER NOT NULL DEFAULT 1 CHECK (available IN (0, 1)),
                 last_seen_scan INTEGER REFERENCES scan_runs(id),
                 synthetic INTEGER NOT NULL DEFAULT 0 CHECK (synthetic IN (0, 1)),
                 change_token TEXT NOT NULL DEFAULT '',
                 synthetic_ordinal INTEGER,
                 pending_scan INTEGER REFERENCES scan_runs(id)
             );
             CREATE TABLE edit_state (
                 asset_id TEXT PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
                 exposure_ev REAL NOT NULL DEFAULT 0.0
                     CHECK (exposure_ev BETWEEN -5.0 AND 5.0),
                 updated_unix_ms INTEGER NOT NULL
             ) WITHOUT ROWID;
             PRAGMA user_version = 4;",
        )
        .expect("legacy schema");
    let canonical = fs::canonicalize(source).expect("canonical");
    for (id, path, synthetic, exposure) in [
        (
            "legacy-asset",
            canonical.to_str().expect("utf8"),
            0,
            Some(1.234_567),
        ),
        ("synthetic-asset", "/synthetic/0001.jpg", 1, Some(-2.0)),
        ("unedited-asset", "/elsewhere/unedited.pef", 0, None),
    ] {
        connection
            .execute(
                "INSERT INTO assets (
                     id, source_path, file_name, extension, byte_size, modified_ns,
                     source_hash, width, height, synthetic
                 ) VALUES (?1, ?2, 'x', 'pef', 3, 1, 'hash', 10, 10, ?3)",
                params![id, path, synthetic],
            )
            .expect("asset");
        if let Some(exposure) = exposure {
            connection
                .execute(
                    "INSERT INTO edit_state (asset_id, exposure_ev, updated_unix_ms)
                     VALUES (?1, ?2, 1)",
                    params![id, exposure],
                )
                .expect("edit");
        }
    }
}

#[test]
fn legacy_spike_exposure_migrates_forward_once_and_loads() {
    let workspace = Workspace::new("legacy");
    let source = workspace.source("legacy.pef");
    create_legacy_v4_catalog(&workspace.catalog(), &source);

    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        catalog.develop_component_version().expect("version"),
        DEVELOP_COMPONENT_VERSION
    );
    let photo = catalog.photo_for_source(&source).expect("photo");
    assert_eq!(
        photo.as_str(),
        "legacy-asset",
        "the legacy asset id is kept"
    );
    let document = catalog.load(&photo).expect("load");
    assert_eq!(
        document.committed().adjustments.light.exposure_ev,
        1.234_567_f32
    );
    assert_eq!(document.committed().process_version, ProcessVersion::V1);
    assert!(document.history().is_empty());
    drop(catalog);

    let connection = Connection::open(workspace.catalog()).expect("inspect");
    let (user_version, legacy_exposure, imported): (i64, f64, i64) = connection
        .query_row(
            "SELECT (SELECT user_version FROM pragma_user_version),
                    (SELECT exposure_ev FROM edit_state WHERE asset_id = 'legacy-asset'),
                    (SELECT COUNT(*) FROM develop_state)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("inspect");
    assert_eq!(user_version, 4, "the spike schema version is untouched");
    assert_eq!(
        legacy_exposure, 1.234_567,
        "legacy rows are read, not modified"
    );
    assert_eq!(
        imported, 1,
        "synthetic and unedited assets are not imported"
    );
    let schema_columns: (i64, i64) = connection
        .query_row(
            "SELECT schema_version, process_version FROM develop_state",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("versions");
    assert_eq!(
        schema_columns,
        (i64::from(develop_settings::SETTINGS_SCHEMA_VERSION), 1),
        "imported at the current schema"
    );
    connection
        .execute(
            "UPDATE edit_state SET exposure_ev = -4.0 WHERE asset_id = 'legacy-asset'",
            [],
        )
        .expect("later legacy write");
    drop(connection);

    let catalog = EditCatalog::open(&workspace.catalog()).expect("reopen");
    let reloaded = catalog.load(&photo).expect("reload");
    assert_eq!(
        reloaded.committed().adjustments.light.exposure_ev,
        1.234_567_f32,
        "the import is one-time and forward-only"
    );
}

#[test]
fn newer_component_schema_and_corrupt_documents_are_rejected() {
    let workspace = Workspace::new("newer");
    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    let photo = catalog
        .photo_for_source(&workspace.source("a.pef"))
        .expect("photo");
    let mut document = catalog.load(&photo).expect("load");
    drag(&mut document, &[1.0]);
    catalog.save(&photo, &document).expect("save");
    drop(catalog);

    let connection = Connection::open(workspace.catalog()).expect("raw");
    connection
        .execute(
            "UPDATE develop_state SET settings_json = '{\"schema_version\":99}'",
            [],
        )
        .expect("corrupt");
    let catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    assert!(matches!(
        catalog.load(&photo),
        Err(CatalogError::Settings(_))
    ));
    drop(catalog);
    connection
        .execute(
            "UPDATE catalog_components SET version = ?1 WHERE component = 'develop'",
            [DEVELOP_COMPONENT_VERSION + 1],
        )
        .expect("future");
    assert!(matches!(
        EditCatalog::open(&workspace.catalog()),
        Err(CatalogError::NewerSchema { .. })
    ));
}

/// #368: which photos use a LUT or profile, and LUT names kept in step with
/// the store, without changing anything else.
#[test]
fn lut_and_profile_uses_are_found_and_lut_names_follow_a_rename() {
    let workspace = Workspace::new("lut-uses");
    let mut catalog = EditCatalog::open(&workspace.catalog()).expect("open");
    let with_lut = workspace.source("a.pef");
    let with_profile = workspace.source("b.pef");
    let plain = workspace.source("c.pef");
    let id = "ab".repeat(32);
    let other = "cd".repeat(32);

    let photo = catalog.photo_for_source(&with_lut).expect("a");
    let mut document = EditDocument::default();
    let looked = Adjustments {
        lut: develop_settings::LutAdjustments::with_lut(&id, "Old", Default::default()),
        ..Adjustments::default()
    };
    assert!(document.apply_adjustments(looked.clone(), "LUT"));
    let mut brighter = looked.clone();
    exposure().set(&mut brighter, 1.0).expect("set");
    assert!(document.apply_adjustments(brighter.clone(), "Exposure"));
    catalog.save(&photo, &document).expect("save");

    let photo_b = catalog.photo_for_source(&with_profile).expect("b");
    let mut document_b = EditDocument::default();
    let profiled = Adjustments {
        profile: develop_settings::ProfileAdjustments::named("Film X"),
        lut: develop_settings::LutAdjustments::with_lut(&other, "Other", Default::default()),
        ..Adjustments::default()
    };
    assert!(document_b.apply_adjustments(profiled, "Profile"));
    catalog.save(&photo_b, &document_b).expect("save");
    let photo_c = catalog.photo_for_source(&plain).expect("c");
    let mut document_c = EditDocument::default();
    let mut exposed = Adjustments::default();
    exposure().set(&mut exposed, -1.0).expect("set");
    assert!(document_c.apply_adjustments(exposed, "Exposure"));
    catalog.save(&photo_c, &document_c).expect("save");

    let canonical = |path: &Path| fs::canonicalize(path).unwrap();
    assert_eq!(
        catalog.photos_using_lut(&id).unwrap(),
        vec![canonical(&with_lut)]
    );
    assert_eq!(
        catalog.photos_using_profile("Film X").unwrap(),
        vec![canonical(&with_profile)]
    );
    assert!(catalog.photos_using_profile("Film").unwrap().is_empty());

    let changed = catalog
        .rename_luts(|lut, _| (lut == id).then(|| "New".to_owned()))
        .expect("rename");
    assert_eq!(changed, 1);
    let mut restored = catalog.load(&photo).expect("load");
    let mut expected = brighter.clone();
    expected.lut.name = "New".to_owned();
    assert_eq!(restored.committed().adjustments, expected);
    // The history follows, so undoing the exposure keeps the new name.
    assert!(restored.undo());
    assert_eq!(restored.committed().adjustments.lut.name, "New");
    assert_eq!(
        catalog
            .load(&photo_b)
            .unwrap()
            .committed()
            .adjustments
            .lut
            .name,
        "Other"
    );
    assert_eq!(
        catalog
            .rename_luts(|lut, _| (lut == id).then(|| "New".to_owned()))
            .unwrap(),
        0
    );
}
