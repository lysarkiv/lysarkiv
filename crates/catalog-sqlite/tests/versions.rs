//! Versions of a photo (#320): the library v17 migration and the catalog
//! API.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    CacheEntry, CatalogError, CollectionKind, EditCatalog, FileIdentity, LIBRARY_COMPONENT_VERSION,
    Library, ORIGINAL_VERSION_NAME, PhotoId, PreviewKind, PreviewOrigin, SourceFile, Storage,
    VersionId, catalog_backups,
};
use develop_settings::{ControlId, ControlSpec, EditDocument, control};
use photo_metadata::DescriptiveEdits;
use rusqlite::Connection;
use rusqlite::types::Value;

mod common;
use common::DOWNGRADE_TO_V16;

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-versions-{name}-{}-{}",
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

    fn raw(&self) -> Connection {
        Connection::open(self.catalog()).expect("raw")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn catalog_with_photos(workspace: &Workspace, count: usize) -> (Library, Vec<PhotoId>) {
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library
        .open_root(&workspace.0.join("photos"))
        .expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let files: Vec<SourceFile> = (0..count)
        .map(|index| {
            let path = workspace.0.join("photos").join(format!("{index:03}.raf"));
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
    let ids = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    (library, ids)
}

fn exposure() -> &'static ControlSpec {
    control(ControlId::EXPOSURE.as_str()).expect("exposure")
}

/// Commits one exposure step.
fn expose(document: &mut EditDocument, value: f32) {
    document.preview(exposure(), value).expect("preview");
    assert!(document.commit_control(exposure()));
}

fn exposure_of(document: &EditDocument) -> f32 {
    document.committed().adjustments.light.exposure_ev
}

fn preview_entry(key: &str) -> CacheEntry {
    CacheEntry {
        kind: PreviewKind::Preview,
        storage: Storage::Cache,
        cache_key: key.to_owned(),
        pipeline_version: 1,
        origin: PreviewOrigin::Developed,
        width: 2048,
        height: 1365,
        byte_size: 1000,
        source_fingerprint: "fp".to_owned(),
        edit_revision: Some(key.to_owned()),
    }
}

/// Every row of every table, as text, by table: what a migration must keep.
fn dump(connection: &Connection) -> BTreeMap<String, Vec<Vec<String>>> {
    let tables: Vec<String> = connection
        .prepare(
            "SELECT name FROM sqlite_schema
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
                 AND name != 'catalog_changes' ORDER BY name",
        )
        .expect("tables")
        .query_map([], |row| row.get(0))
        .expect("tables")
        .collect::<Result<_, _>>()
        .expect("tables");
    tables
        .into_iter()
        .map(|table| {
            let mut statement = connection
                .prepare(&format!("SELECT * FROM \"{table}\""))
                .expect("select");
            let width = statement.column_count();
            let mut rows: Vec<Vec<String>> = statement
                .query_map([], |row| {
                    (0..width)
                        .map(|index| row.get::<_, Value>(index).map(|value| format!("{value:?}")))
                        .collect()
                })
                .expect("rows")
                .collect::<Result<_, _>>()
                .expect("rows");
            rows.sort();
            (table, rows)
        })
        .collect()
}

fn column_names(connection: &Connection, table: &str) -> Vec<String> {
    connection
        .prepare(&format!("SELECT * FROM \"{table}\""))
        .expect("select")
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_v16_catalog_migrates_keeping_every_row_and_id() {
    let workspace = Workspace::new("migrate");
    let (mut library, ids) = catalog_with_photos(&workspace, 4);
    // Edits with history on two photos, three steps on the first.
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    for (id, values) in [(&ids[0], &[0.5, 1.0, 1.5][..]), (&ids[2], &[-0.5][..])] {
        let mut document = edits.load(id).expect("load");
        for value in values {
            expose(&mut document, *value);
        }
        edits.save(id, &document).expect("save");
    }
    drop(edits);
    // Culling, a descriptive edit, keywords, collections and a preview.
    library.set_rating(&ids[0..2], 4).expect("rate");
    library
        .set_descriptive_edits(&[(
            ids[1].clone(),
            DescriptiveEdits {
                title: Some("Harbour".to_owned()),
                ..Default::default()
            },
        )])
        .expect("describe");
    library
        .assign_keywords(
            &ids[0..3],
            &[catalog_sqlite::KeywordTarget::Path(vec![
                "Places".to_owned(),
                "Harbour".to_owned(),
            ])],
            &[],
        )
        .expect("keywords");
    let quick = library.quick_collection().expect("quick");
    library.add_to_collection(quick, &ids[1..3]).expect("quick");
    let set = library
        .create_collection(CollectionKind::Set, "Trips", None)
        .expect("set");
    let trip = library
        .create_collection(CollectionKind::Collection, "Lisbon", Some(set.id))
        .expect("collection");
    library.add_to_collection(trip.id, &ids).expect("add");
    library
        .record_preview(&ids[0], &preview_entry("p0"), true)
        .expect("preview");
    library.set_preview_budget(123_456).expect("budget");
    drop(library);

    // Back to v16, then the rows v16 had that the API above cannot write
    // without a real import: a Lightroom import, link and develop report,
    // a thumbnail, and sidecar stamps.
    let raw = workspace.raw();
    raw.execute_batch(DOWNGRADE_TO_V16).expect("downgrade");
    raw.execute_batch(&format!(
        "PRAGMA foreign_keys = ON;
         INSERT INTO lightroom_imports (id, catalog_path, policy, summary_json, imported_unix_ms)
             VALUES (7, '/lr/Cat.lrcat', 'skip', '{{}}', 5);
         INSERT INTO lightroom_links (photo_id, catalog_path, import_id, image_id, image_uuid,
                                      lightroom_path)
             VALUES ('{a}', '/lr/Cat.lrcat', 7, 42, 'uuid-42', '/old/000.raf');
         INSERT INTO lightroom_develop (photo_id, import_id, history_seq, report_json, delta_e)
             VALUES ('{a}', 7, 2, '{{\"carried\":[]}}', 1.25);
         INSERT INTO preview_cache (photo_id, kind, cache_key, pipeline_version, origin, encoding,
                                    width, height, byte_size, source_fingerprint,
                                    created_unix_ms, store)
             VALUES ('{b}', 'thumbnail', 't1', 1, 'embedded', 'jpeg', 512, 341, 99, 'fp', 3,
                     'durable');
         INSERT INTO photo_sidecars (photo_id, file_name, byte_size, modified_ns)
             VALUES ('{a}', '000.xmp', 812, 77), ('{b}', '001.xmp', 640, 78);",
        a = ids[0].as_str(),
        b = ids[1].as_str(),
    ))
    .expect("v16 rows");
    let before = dump(&raw);
    let foreign = |connection: &Connection| -> i64 {
        connection
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .expect("foreign keys")
    };
    assert_eq!(foreign(&raw), 0, "the v16 fixture is consistent");
    for table in [
        "develop_state",
        "develop_history",
        "preview_cache",
        "collection_photos",
        "lightroom_develop",
        "photo_sidecars",
        "lightroom_links",
    ] {
        assert!(!before[table].is_empty(), "{table} has rows to migrate");
    }
    assert_eq!(before["develop_history"].len(), 4);
    drop(raw);

    let library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    let backups = catalog_backups(&workspace.catalog()).expect("backups");
    assert!(
        backups
            .iter()
            .any(|path| path.to_string_lossy().ends_with("-before-library-v17")),
        "{backups:?}"
    );
    let raw = workspace.raw();
    let after = dump(&raw);
    assert_eq!(foreign(&raw), 0);
    let integrity: String = raw
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity");
    assert_eq!(integrity, "ok");

    // Every table but the five rebuilt ones and `photos` is untouched.
    let rebuilt = [
        "develop_state",
        "develop_history",
        "preview_cache",
        "collection_photos",
        "lightroom_develop",
    ];
    for (table, rows) in &before {
        if table == "catalog_components" || table == "photos" {
            continue;
        }
        assert_eq!(after.get(table), Some(rows), "{table} kept every row");
    }
    // The rebuilt tables key on the version, whose id is the photo's.
    for table in rebuilt {
        let columns = column_names(&raw, table);
        assert!(columns.contains(&"version_id".to_owned()), "{columns:?}");
        assert!(!columns.contains(&"photo_id".to_owned()), "{columns:?}");
    }
    // `photos` gained only `current_version`, set to the photo's own id.
    let photo_columns = column_names(&raw, "photos");
    assert_eq!(
        photo_columns.last().map(String::as_str),
        Some("current_version")
    );
    let without_current: Vec<Vec<String>> = {
        let mut rows: Vec<Vec<String>> = after["photos"]
            .iter()
            .map(|row| row[..row.len() - 1].to_vec())
            .collect();
        rows.sort();
        rows
    };
    assert_eq!(without_current, before["photos"]);
    let versions: Vec<(String, String, String, i64, String)> = raw
        .prepare(
            "SELECT v.id, v.photo_id, v.name, v.position, p.current_version
             FROM versions v JOIN photos p ON p.id = v.photo_id ORDER BY v.id",
        )
        .expect("versions")
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .expect("versions")
        .collect::<Result<_, _>>()
        .expect("versions");
    assert_eq!(versions.len(), ids.len());
    for (id, photo, name, position, current) in versions {
        assert_eq!(
            (&id, &name, position),
            (&photo, &ORIGINAL_VERSION_NAME.to_owned(), 0)
        );
        assert_eq!(current, id);
    }
    let indexes: Vec<String> = raw
        .prepare("SELECT name FROM sqlite_schema WHERE type IN ('index', 'trigger') ORDER BY name")
        .expect("indexes")
        .query_map([], |row| row.get(0))
        .expect("indexes")
        .collect::<Result<_, _>>()
        .expect("indexes");
    for name in [
        "develop_state_process",
        "preview_cache_eviction",
        "collection_photos_version",
        "lightroom_develop_import",
        "versions_photo",
        "photos_first_version",
    ] {
        assert!(indexes.contains(&name.to_owned()), "{name} in {indexes:?}");
    }
    drop(raw);

    // The API reads the same looks through the current version.
    let edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let document = edits.load(&ids[0]).expect("load");
    assert_eq!(exposure_of(&document), 1.5);
    assert_eq!(document.history().len(), 3);
    assert_eq!(
        edits
            .load_version(&VersionId::original_of(&ids[0]))
            .expect("version"),
        document
    );
    assert_eq!(
        library.photo_collections(&ids[3]).expect("in"),
        vec![trip.id]
    );
    assert!(library.stored_preview(&ids[0]).expect("preview").is_some());
    assert!(
        library
            .photo(&ids[1])
            .expect("photo")
            .expect("photo")
            .thumbnail
            .is_some()
    );
    assert!(
        library
            .lightroom_develop_report(&ids[0])
            .expect("report")
            .is_some()
    );
    assert_eq!(library.sidecar_stamps(&ids[0]).expect("stamps").len(), 1);
}

#[test]
fn a_new_photo_gets_its_original_version() {
    let workspace = Workspace::new("trigger");
    let (library, ids) = catalog_with_photos(&workspace, 1);
    let versions = library.versions(&ids[0]).expect("versions");
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].id, VersionId::original_of(&ids[0]));
    assert_eq!(versions[0].name, ORIGINAL_VERSION_NAME);
    assert!(versions[0].current);
    assert_eq!(
        library.current_version(&ids[0]).expect("current"),
        versions[0].id
    );
    // Open Files makes photos through the edit catalog.
    let path = workspace.0.join("photos").join("opened.raf");
    fs::write(&path, b"raw").expect("source");
    let opened = EditCatalog::open(&workspace.catalog())
        .expect("edits")
        .photo_for_source(&path)
        .expect("photo");
    assert_eq!(
        library.current_version(&opened).expect("current"),
        VersionId::original_of(&opened)
    );
}

#[test]
fn a_new_version_copies_the_look_and_becomes_current() {
    let workspace = Workspace::new("create");
    let (mut library, ids) = catalog_with_photos(&workspace, 1);
    let photo = &ids[0];
    let original = VersionId::original_of(photo);
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let mut document = edits.load(photo).expect("load");
    expose(&mut document, 0.7);
    edits.save(photo, &document).expect("save");

    let created = library.create_version(&original, None).expect("create");
    assert_eq!(created.previous_current, original);
    let version = &created.version;
    assert_eq!(version.name, "Version 2");
    assert_eq!(version.position, 1);
    assert!(version.current);
    assert_eq!(library.current_version(photo).expect("current"), version.id);

    let copy = edits.load_version(&version.id).expect("copy");
    assert_eq!(exposure_of(&copy), 0.7);
    assert_eq!(copy.history().len(), 1);
    assert_eq!(copy.history().undo_label(), Some("Created from Original"));

    // Calls by photo now act on the new version; the original keeps its look.
    let mut current = edits.load(photo).expect("load");
    assert_eq!(current, copy);
    expose(&mut current, -1.0);
    edits.save(photo, &current).expect("save");
    assert_eq!(
        exposure_of(&edits.load_version(&version.id).expect("v2")),
        -1.0
    );
    assert_eq!(
        exposure_of(&edits.load_version(&original).expect("v1")),
        0.7
    );

    // The next default name skips names in use, ignoring case.
    library
        .rename_version(&original, "version 3")
        .expect("rename");
    let third = library.create_version(&version.id, None).expect("third");
    assert_eq!(third.version.name, "Version 4");
    assert_eq!(
        edits
            .load_version(&third.version.id)
            .expect("third")
            .history()
            .undo_label(),
        Some("Created from Version 2")
    );
    let named = library
        .create_version(&original, Some("  B&W  "))
        .expect("named");
    assert_eq!(named.version.name, "B&W");
    assert!(matches!(
        library.create_version(&original, Some("b&w")),
        Err(CatalogError::VersionNameTaken(_))
    ));
    assert!(matches!(
        library.create_version(&VersionId::from_catalog("nope"), None),
        Err(CatalogError::UnknownVersion(_))
    ));

    // Undo takes the version away and makes the previous one current.
    let undone = library.undo_create_version(&named).expect("undo");
    assert_eq!(
        library.current_version(photo).expect("current"),
        third.version.id
    );
    library.restore_version(&undone).expect("redo");
    assert_eq!(
        library.current_version(photo).expect("current"),
        named.version.id
    );
    assert_eq!(library.versions(photo).expect("versions").len(), 4);
}

#[test]
fn rename_make_current_and_reorder_return_what_undo_needs() {
    let workspace = Workspace::new("edit");
    let (mut library, ids) = catalog_with_photos(&workspace, 2);
    let photo = &ids[0];
    let original = VersionId::original_of(photo);
    let second = library
        .create_version(&original, Some("Colour"))
        .expect("create")
        .version
        .id;
    let third = library
        .create_version(&original, Some("Mono"))
        .expect("create")
        .version
        .id;

    assert_eq!(
        library.rename_version(&second, "Warm").expect("rename"),
        "Colour"
    );
    assert!(matches!(
        library.rename_version(&second, "mono"),
        Err(CatalogError::VersionNameTaken(_))
    ));
    assert!(matches!(
        library.rename_version(&second, "  "),
        Err(CatalogError::InvalidVersion(_))
    ));
    // Renaming a version to its own name in other case is allowed.
    library.rename_version(&second, "WARM").expect("same");
    assert_eq!(
        library.version(&second).expect("read").expect("there").name,
        "WARM"
    );

    assert_eq!(library.make_current(&second).expect("current"), third);
    assert_eq!(library.make_current(&third).expect("back"), second);

    let before = library
        .reorder_versions(photo, &[third.clone(), original.clone(), second.clone()])
        .expect("reorder");
    assert_eq!(
        before,
        vec![original.clone(), second.clone(), third.clone()]
    );
    let order: Vec<(VersionId, u32)> = library
        .versions(photo)
        .expect("versions")
        .into_iter()
        .map(|version| (version.id, version.position))
        .collect();
    assert_eq!(
        order,
        vec![
            (third.clone(), 0),
            (original.clone(), 1),
            (second.clone(), 2)
        ]
    );
    for wrong in [
        vec![third.clone(), original.clone()],
        vec![third.clone(), original.clone(), original.clone()],
        vec![
            third.clone(),
            original.clone(),
            VersionId::original_of(&ids[1]),
        ],
    ] {
        assert!(matches!(
            library.reorder_versions(photo, &wrong),
            Err(CatalogError::InvalidVersion(_))
        ));
    }
    library.reorder_versions(photo, &before).expect("undo");
    assert_eq!(
        library
            .versions(photo)
            .expect("versions")
            .into_iter()
            .map(|version| version.id)
            .collect::<Vec<_>>(),
        before
    );
}

#[test]
fn deleting_a_version_keeps_the_file_and_undo_restores_it_exactly() {
    let workspace = Workspace::new("delete");
    let (mut library, ids) = catalog_with_photos(&workspace, 1);
    let photo = &ids[0];
    let original = VersionId::original_of(photo);
    assert!(matches!(
        library.delete_version(&original),
        Err(CatalogError::InvalidVersion(_))
    ));
    // Cache keys do not include the version: a fresh version renders the
    // same preview as its source, under the same key.
    library
        .record_preview(photo, &preview_entry("shared"), false)
        .expect("preview");
    let mono = library
        .create_version(&original, Some("Mono"))
        .expect("create")
        .version
        .id;
    let last = library
        .create_version(&original, Some("Last"))
        .expect("create")
        .version
        .id;
    library.make_current(&mono).expect("current");
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let mut document = edits.load_version(&mono).expect("load");
    expose(&mut document, 2.0);
    expose(&mut document, 2.5);
    edits.save_version(&mono, &document).expect("save");
    let collection = library
        .create_collection(CollectionKind::Collection, "Portfolio", None)
        .expect("collection");
    library
        .add_to_collection(collection.id, std::slice::from_ref(photo))
        .expect("add");
    library
        .record_preview(photo, &preview_entry("shared"), false)
        .expect("preview");
    workspace
        .raw()
        .execute(
            "INSERT INTO preview_cache (version_id, kind, cache_key, pipeline_version, origin,
                                        encoding, width, height, byte_size,
                                        source_fingerprint, created_unix_ms, store)
             VALUES (?1, 'thumbnail', 'mono-thumb', 1, 'developed', 'jpeg', 512, 341, 99,
                     'fp', 3, 'cache')",
            [mono.as_str()],
        )
        .expect("thumbnail");
    library
        .set_rating(std::slice::from_ref(photo), 3)
        .expect("rate");
    let rows_before = dump(&workspace.raw());

    let deleted = library.delete_version(&mono).expect("delete");
    assert_eq!(deleted.version.name, "Mono");
    assert!(deleted.version.current);
    // Only the file no other version uses is handed back to delete;
    // Original's preview keeps its file.
    assert_eq!(
        deleted
            .previews
            .iter()
            .map(|entry| entry.cache_key.as_str())
            .collect::<Vec<_>>(),
        vec!["mono-thumb"]
    );
    assert_eq!(
        library.stored_preview(photo).expect("preview").map(|_| ()),
        None,
        "Last, now current, has no preview of its own"
    );
    library.make_current(&original).expect("current");
    assert_eq!(
        library
            .stored_preview(photo)
            .expect("preview")
            .expect("Original keeps its preview")
            .entry
            .cache_key,
        "shared"
    );
    library.make_current(&last).expect("current");
    // The next version in the stack is current; the file and the photo's
    // shared rows stay.
    assert_eq!(library.current_version(photo).expect("current"), last);
    assert!(workspace.0.join("photos").join("000.raf").exists());
    let photo_row = library.photo(photo).expect("photo").expect("still there");
    assert_eq!(photo_row.culling.rating, 3);
    assert!(
        library
            .photo_collections(photo)
            .expect("collections")
            .is_empty()
    );
    assert_eq!(
        library
            .versions(photo)
            .expect("versions")
            .iter()
            .map(|version| (version.name.as_str(), version.position))
            .collect::<Vec<_>>(),
        vec![("Original", 0), ("Last", 1)]
    );
    assert!(matches!(
        edits.load_version(&mono),
        Err(CatalogError::UnknownVersion(_))
    ));

    library.restore_version(&deleted).expect("undo");
    let mut rows_after = dump(&workspace.raw());
    // Previews render again; everything else is back as it was.
    let mut expected = rows_before;
    expected.remove("preview_cache");
    rows_after.remove("preview_cache");
    assert_eq!(rows_after, expected);
    assert_eq!(library.current_version(photo).expect("current"), mono);
    assert_eq!(
        library.photo_collections(photo).expect("collections"),
        vec![collection.id]
    );
    assert!(matches!(
        library.restore_version(&deleted),
        Err(CatalogError::InvalidVersion(_))
    ));

    // A collection deleted meanwhile is left out of the restore.
    let again = library.delete_version(&mono).expect("delete again");
    library.delete_collection(collection.id).expect("delete");
    library.restore_version(&again).expect("restore");
    assert!(
        library
            .photo_collections(photo)
            .expect("collections")
            .is_empty()
    );
    assert_eq!(exposure_of(&edits.load_version(&mono).expect("mono")), 2.5);
}

#[test]
fn collections_keep_the_version_that_was_current_when_added() {
    let workspace = Workspace::new("collections");
    let (mut library, ids) = catalog_with_photos(&workspace, 1);
    let photo = &ids[0];
    let original = VersionId::original_of(photo);
    let collection = library
        .create_collection(CollectionKind::Collection, "Family", None)
        .expect("collection");
    let colour = library
        .create_version(&original, Some("Colour"))
        .expect("create")
        .version
        .id;
    assert_eq!(
        library
            .add_to_collection(collection.id, std::slice::from_ref(photo))
            .expect("add"),
        vec![photo.clone()]
    );
    library.make_current(&original).expect("current");
    // Still the colour version; adding the photo again adds nothing.
    assert!(
        library
            .add_to_collection(collection.id, std::slice::from_ref(photo))
            .expect("again")
            .is_empty()
    );
    let removed = library
        .remove_from_collection(collection.id, std::slice::from_ref(photo))
        .expect("remove");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].version, colour);
    library
        .restore_memberships(collection.id, &removed)
        .expect("undo");
    let members: Vec<String> = workspace
        .raw()
        .prepare("SELECT version_id FROM collection_photos WHERE collection_id = ?1")
        .expect("members")
        .query_map([collection.id.value()], |row| row.get(0))
        .expect("members")
        .collect::<Result<_, _>>()
        .expect("members");
    assert_eq!(members, vec![colour.as_str().to_owned()]);
    assert_eq!(
        library
            .collections()
            .expect("collections")
            .into_iter()
            .find(|row| row.id == collection.id)
            .expect("family")
            .photos,
        1
    );
}

#[test]
fn removing_a_photo_takes_its_versions_and_undo_brings_them_back() {
    let workspace = Workspace::new("remove");
    let (mut library, ids) = catalog_with_photos(&workspace, 2);
    let photo = &ids[0];
    let original = VersionId::original_of(photo);
    library.rename_version(&original, "Colour").expect("rename");
    let mono = library
        .create_version(&original, Some("Mono"))
        .expect("create")
        .version
        .id;
    library
        .reorder_versions(photo, &[mono.clone(), original.clone()])
        .expect("order");
    let collection = library
        .create_collection(CollectionKind::Collection, "Prints", None)
        .expect("collection");
    library
        .add_to_collection(collection.id, std::slice::from_ref(photo))
        .expect("add");
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let mut document = edits.load_version(&original).expect("load");
    expose(&mut document, 1.0);
    edits.save_version(&original, &document).expect("save");
    let summary = library
        .removal_summary(std::slice::from_ref(photo))
        .expect("summary");
    assert_eq!((summary.developed, summary.collections), (1, 1));
    let before = dump(&workspace.raw());

    let removed = library
        .remove_photos(std::slice::from_ref(photo), &[])
        .expect("remove");
    let raw = workspace.raw();
    let left: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM versions WHERE photo_id = ?1",
            [photo.as_str()],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(left, 0);
    drop(raw);

    let restored = library.restore_removed(&removed).expect("undo");
    assert_eq!(restored.photos, 1);
    let after = dump(&workspace.raw());
    for table in [
        "photos",
        "versions",
        "develop_state",
        "develop_history",
        "collection_photos",
    ] {
        assert_eq!(after[table], before[table], "{table}");
    }
    assert_eq!(library.current_version(photo).expect("current"), mono);
    // Only the photo's own rows went with it: the other photo kept its
    // version through the remove.
    assert_eq!(library.versions(&ids[1]).expect("other").len(), 1);
}

#[test]
fn group_edits_and_thumbnails_follow_the_current_version() {
    let workspace = Workspace::new("current");
    let (mut library, ids) = catalog_with_photos(&workspace, 2);
    let original = VersionId::original_of(&ids[0]);
    let second = library
        .create_version(&original, None)
        .expect("create")
        .version
        .id;
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let members = edits
        .apply_group(&ids, |document| {
            expose(document, 0.3);
            true
        })
        .expect("group");
    assert_eq!(members.len(), 2);
    assert_eq!(exposure_of(&edits.load_version(&second).expect("v2")), 0.3);
    assert_eq!(
        exposure_of(&edits.load_version(&original).expect("v1")),
        0.0
    );
    edits.undo_group(&members).expect("undo");
    assert_eq!(exposure_of(&edits.load_version(&second).expect("v2")), 0.0);

    library
        .record_preview(&ids[0], &preview_entry("second"), false)
        .expect("record");
    assert_eq!(
        library
            .stored_preview(&ids[0])
            .expect("stored")
            .expect("one")
            .entry
            .cache_key,
        "second"
    );
    library.make_current(&original).expect("current");
    assert!(library.stored_preview(&ids[0]).expect("stored").is_none());
    assert!(
        !library
            .photo(&ids[0])
            .expect("photo")
            .expect("photo")
            .has_develop_state
    );
    // Forgetting a preview by its key finds it on a version that is not
    // current.
    assert_eq!(
        library
            .remove_previews(&[(ids[0].clone(), "second".to_owned())])
            .expect("forget"),
        1
    );
}

#[test]
fn a_group_undo_acts_on_the_version_it_edited() {
    let workspace = Workspace::new("group-undo");
    let (mut library, ids) = catalog_with_photos(&workspace, 2);
    let original = VersionId::original_of(&ids[0]);
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    // The group step is step 1 of each Original's history.
    let members = edits
        .apply_group(&ids, |document| {
            expose(document, 0.7);
            true
        })
        .expect("group");
    assert!(members.iter().all(|member| member.seq == 1));
    assert_eq!(members[0].version, original);
    // A new version starts with its own step 1 ("Created from Original")
    // and becomes current.
    let second = library
        .create_version(&original, None)
        .expect("create")
        .version
        .id;
    assert_eq!(exposure_of(&edits.load_version(&second).expect("v2")), 0.7);

    assert_eq!(edits.undo_group(&members).expect("undo"), ids);
    assert_eq!(
        exposure_of(&edits.load_version(&original).expect("v1")),
        0.0
    );
    let second_document = edits.load_version(&second).expect("v2");
    assert_eq!(exposure_of(&second_document), 0.7);
    assert!(second_document.history().undo_seq().is_some());
    assert_eq!(edits.redo_group(&members).expect("redo"), ids);
    assert_eq!(
        exposure_of(&edits.load_version(&original).expect("v1")),
        0.7
    );

    // A version deleted since is left alone.
    let third = library
        .create_version(&original, Some("Third"))
        .expect("create")
        .version
        .id;
    let later = edits
        .apply_group(std::slice::from_ref(&ids[0]), |document| {
            expose(document, 1.5);
            true
        })
        .expect("group");
    assert_eq!(later[0].version, third);
    library.delete_version(&third).expect("delete");
    assert!(edits.undo_group(&later).expect("undo").is_empty());
}

#[test]
fn stacks_count_versions_and_collections_hold_exact_versions() {
    let workspace = Workspace::new("stacks");
    let (mut library, ids) = catalog_with_photos(&workspace, 2);
    let photo = &ids[0];
    let original = VersionId::original_of(photo);
    let bw = library
        .create_version(&original, Some("B&W"))
        .expect("create")
        .version
        .id;
    let rows = library.all_photos(&Default::default()).expect("rows");
    let counts: Vec<u32> = rows.iter().map(|row| row.version_count).collect();
    assert_eq!(counts, [2, 1]);

    let collection = library
        .create_collection(CollectionKind::Collection, "Portfolio", None)
        .expect("collection")
        .id;
    // Both looks of one photo can be in the same collection.
    library
        .add_to_collection(collection, std::slice::from_ref(photo))
        .expect("current");
    let added = library
        .add_versions_to_collection(collection, &[bw.clone(), original.clone()])
        .expect("exact");
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].version, original);
    assert_eq!(
        library
            .collection_member_versions(collection)
            .expect("members"),
        [bw.clone(), original.clone()].into_iter().collect()
    );
    let shown = library.collection_versions(collection).expect("shown");
    let names: Vec<&str> = shown[photo].iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["Original", "B&W"]);

    let removed = library
        .remove_versions_from_collection(collection, std::slice::from_ref(&original))
        .expect("remove one");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].photo, *photo);
    let shown = library.collection_versions(collection).expect("shown");
    assert_eq!(shown[photo].len(), 1);
    assert_eq!(shown[photo][0].id, bw);
    library
        .restore_memberships(collection, &removed)
        .expect("undo");
    assert_eq!(
        library.collection_versions(collection).expect("shown")[photo].len(),
        2
    );
}

#[test]
fn smart_rules_on_a_look_match_single_versions() {
    let workspace = Workspace::new("smart-versions");
    let (mut library, ids) = catalog_with_photos(&workspace, 2);
    let photo = &ids[0];
    let original = VersionId::original_of(photo);
    let bw = library
        .create_version(&original, Some("B&W"))
        .expect("create")
        .version
        .id;
    let smart = |library: &mut Library, json: serde_json::Value| {
        let rules = catalog_sqlite::CollectionRules::from_value(&json).expect("rules");
        let name = format!("Smart {}", json["rules"][0]);
        library
            .create_smart_collection(&name, None, &rules)
            .expect("smart")
    };
    let rule = |field: &str, op: &str, value: serde_json::Value| serde_json::json!({"rules": [{"field": field, "op": op, "value": value}]});
    // A new version has develop settings ("Created from …"), the
    // Original of a never-edited photo has none.
    let edited = smart(&mut library, rule("develop", "is", true.into()));
    assert_eq!(edited.photos, 1);
    let shown = library.collection_versions(edited.id).expect("edited");
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[photo].len(), 1);
    assert_eq!(shown[photo][0].id, bw);

    let named = library
        .create_smart_collection(
            "Named",
            None,
            &catalog_sqlite::CollectionRules::from_value(&rule(
                "version_name",
                "contains",
                "b&w".into(),
            ))
            .expect("rules"),
        )
        .expect("named");
    assert_eq!(named.photos, 1);
    assert_eq!(
        library.collection_photo_ids(named.id).expect("ids"),
        [photo.clone()].into_iter().collect()
    );

    let stacked = smart(&mut library, rule("has_versions", "is", true.into()));
    assert_eq!(stacked.photos, 1);
    // A photo-level rule shows every version of a matching photo.
    assert_eq!(
        library.collection_versions(stacked.id).expect("stacked")[photo].len(),
        2
    );
    let single = smart(&mut library, rule("has_versions", "is", false.into()));
    assert_eq!(
        library.collection_photo_ids(single.id).expect("ids"),
        [ids[1].clone()].into_iter().collect()
    );

    // "Not in Named": the photo with a B&W version is in Named, so it is
    // not "not in" it, even though its Original's name does not match.
    for (op, expected) in [("not_in", &ids[1]), ("in", photo)] {
        let other = smart(
            &mut library,
            rule("collection", op, named.id.value().into()),
        );
        assert_eq!(other.photos, 1, "{op}: count");
        assert_eq!(
            library.collection_photo_ids(other.id).expect("ids"),
            [expected.clone()].into_iter().collect(),
            "{op}: members"
        );
        let shown = library.collection_versions(other.id).expect("versions");
        assert_eq!(
            shown.keys().collect::<Vec<_>>(),
            [expected],
            "{op}: shown versions"
        );
    }
}
