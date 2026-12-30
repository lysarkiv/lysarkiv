//! Library v20 (#518): `catalog_changes.rule_inputs` moves with every
//! change to what smart collection rules read, and only then.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    CacheEntry, FileIdentity, LIBRARY_COMPONENT_VERSION, Library, PhotoId, PreviewKind,
    PreviewOrigin, RULE_INPUT_TABLES, SCAN_BOOKKEEPING, ScanOutcome, SourceFile, Storage,
    catalog_backups, rule_input_trigger,
};
use rusqlite::Connection;

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-rule-inputs-{name}-{}-{}",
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
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn files(workspace: &Workspace) -> Vec<SourceFile> {
    let photos = workspace.0.join("photos");
    ["a.raf", "b.raf"]
        .iter()
        .map(|name| SourceFile {
            path: photos.join(name),
            identity: FileIdentity {
                byte_size: 3,
                modified_ns: 1,
                change_token: "ctime".to_owned(),
            },
        })
        .collect()
}

/// Scans the photos folder, finding `files`.
fn rescan(library: &mut Library, workspace: &Workspace, files: &[SourceFile]) -> Vec<PhotoId> {
    let root = library
        .open_root(&workspace.0.join("photos"))
        .expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let ids = library
        .register(scan, files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    ids
}

/// A catalog with two photos.
fn catalog_with_photos(workspace: &Workspace) -> (Library, Vec<PhotoId>) {
    let mut library = Library::open(&workspace.catalog()).expect("catalog");
    let ids = rescan(&mut library, workspace, &files(workspace));
    (library, ids)
}

fn lightroom_thumbnail(key: &str) -> CacheEntry {
    CacheEntry {
        kind: PreviewKind::Thumbnail,
        storage: Storage::Cache,
        cache_key: key.to_owned(),
        pipeline_version: 1,
        origin: PreviewOrigin::Lightroom,
        width: 512,
        height: 341,
        byte_size: 99,
        source_fingerprint: "lightroom".to_owned(),
        edit_revision: None,
    }
}

#[test]
fn every_table_rules_read_has_its_triggers() {
    let workspace = Workspace::new("triggers");
    drop(Library::open(&workspace.catalog()).expect("catalog"));
    let raw = Connection::open(workspace.catalog()).expect("raw");
    for table in RULE_INPUT_TABLES {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            let name = rule_input_trigger(table, event);
            let on: Option<String> = raw
                .query_row(
                    "SELECT tbl_name FROM sqlite_schema WHERE type = 'trigger' AND name = ?1",
                    [&name],
                    |row| row.get(0),
                )
                .ok();
            assert_eq!(on.as_deref(), Some(table), "{name}");
        }
    }
}

#[test]
fn thumbnails_leave_the_counter_and_a_rating_moves_it() {
    let workspace = Workspace::new("moves");
    let (mut library, ids) = catalog_with_photos(&workspace);
    let watcher = Library::open(&workspace.catalog()).expect("watcher");
    let start = watcher.rule_input_changes().expect("counter");
    for (index, id) in ids.iter().enumerate() {
        let recorded = library
            .set_lightroom_thumbnails(&[(id.clone(), lightroom_thumbnail(&format!("t{index}")))])
            .expect("thumbnail");
        assert_eq!(recorded, std::slice::from_ref(id));
    }
    assert_eq!(watcher.rule_input_changes().expect("counter"), start);
    library.set_rating(&ids[..1], 4).expect("rating");
    assert!(watcher.rule_input_changes().expect("counter") > start);
}

#[test]
fn rescanning_unchanged_files_leaves_the_counter_and_a_missing_one_moves_it() {
    let workspace = Workspace::new("rescan");
    let (mut library, _) = catalog_with_photos(&workspace);
    let watcher = Library::open(&workspace.catalog()).expect("watcher");
    let start = watcher.rule_input_changes().expect("counter");
    let files = files(&workspace);
    rescan(&mut library, &workspace, &files);
    rescan(&mut library, &workspace, &files);
    assert_eq!(watcher.rule_input_changes().expect("counter"), start);
    // b.raf is gone: rules on availability see it.
    rescan(&mut library, &workspace, &files[..1]);
    let missing = watcher.rule_input_changes().expect("counter");
    assert!(missing > start);
    // Back again, online.
    rescan(&mut library, &workspace, &files);
    assert!(watcher.rule_input_changes().expect("counter") > missing);
}

/// The columns of `table`, and the SQL of its update trigger.
fn update_trigger(raw: &Connection, table: &str) -> (Vec<String>, String) {
    let columns = raw
        .prepare("SELECT name FROM pragma_table_info(?1)")
        .expect("columns")
        .query_map([table], |row| row.get(0))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("columns");
    let sql = raw
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type = 'trigger' AND name = ?1",
            [rule_input_trigger(table, "UPDATE")],
            |row| row.get(0),
        )
        .expect("trigger");
    (columns, sql)
}

/// A column added to a table with scan bookkeeping must be watched too:
/// its migration has to create the triggers again, or list it.
#[test]
fn update_triggers_watch_every_column_but_scan_bookkeeping() {
    let workspace = Workspace::new("columns");
    drop(Library::open(&workspace.catalog()).expect("catalog"));
    let raw = Connection::open(workspace.catalog()).expect("raw");
    for (table, ignored) in SCAN_BOOKKEEPING {
        let (columns, sql) = update_trigger(&raw, table);
        for column in &columns {
            let watched = sql.contains(&format!("OLD.\"{column}\" IS NOT NEW.\"{column}\""));
            assert_eq!(
                watched,
                !ignored.contains(&column.as_str()),
                "{table}.{column} in {sql}"
            );
        }
    }
}

#[test]
fn a_v21_archive_migrates_to_v22_and_rescans_leave_the_counter() {
    let workspace = Workspace::new("v21");
    let (library, _) = catalog_with_photos(&workspace);
    drop(library);
    // Back to v21: every update to photos counts.
    let raw = Connection::open(workspace.catalog()).expect("raw");
    let name = rule_input_trigger("photos", "UPDATE");
    raw.execute_batch(&format!(
        "DROP TRIGGER {name};
         CREATE TRIGGER {name} AFTER UPDATE ON photos BEGIN
             UPDATE catalog_changes SET rule_inputs = rule_inputs + 1 WHERE id = 1;
         END;
         UPDATE catalog_components SET version = 21 WHERE component = 'library';"
    ))
    .expect("downgrade");
    drop(raw);

    let mut library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    assert!(
        catalog_backups(&workspace.catalog())
            .expect("backups")
            .iter()
            .any(|path| path.to_string_lossy().ends_with("-before-library-v22"))
    );
    let start = library.rule_input_changes().expect("counter");
    rescan(&mut library, &workspace, &files(&workspace));
    assert_eq!(library.rule_input_changes().expect("counter"), start);
}

#[test]
fn a_v19_archive_migrates_to_v20_keeping_its_photos() {
    let workspace = Workspace::new("v19");
    let (mut library, ids) = catalog_with_photos(&workspace);
    library.set_rating(&ids, 3).expect("rating");
    drop(library);
    // Back to v19: no counter, no triggers.
    let raw = Connection::open(workspace.catalog()).expect("raw");
    for table in RULE_INPUT_TABLES {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            raw.execute_batch(&format!(
                "DROP TRIGGER {}",
                rule_input_trigger(table, event)
            ))
            .expect("drop trigger");
        }
    }
    raw.execute_batch(
        "DROP TABLE catalog_changes;
         UPDATE catalog_components SET version = 19 WHERE component = 'library';",
    )
    .expect("downgrade");
    let photos = |connection: &Connection| -> Vec<(String, i64)> {
        connection
            .prepare("SELECT id, rating FROM photos ORDER BY id")
            .expect("query")
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("rows")
            .collect::<Result<_, _>>()
            .expect("photos")
    };
    let before = photos(&raw);
    drop(raw);

    let mut library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    assert_eq!(LIBRARY_COMPONENT_VERSION, 22);
    assert!(
        catalog_backups(&workspace.catalog())
            .expect("backups")
            .iter()
            .any(|path| path.to_string_lossy().ends_with("-before-library-v20"))
    );
    let raw = Connection::open(workspace.catalog()).expect("raw");
    assert_eq!(photos(&raw), before);
    assert_eq!(library.rule_input_changes().expect("counter"), 0);
    library.set_rating(&ids[..1], 5).expect("rating");
    assert!(library.rule_input_changes().expect("counter") > 0);
}
