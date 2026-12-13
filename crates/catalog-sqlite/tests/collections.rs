use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    CatalogError, CollectionKind, FileIdentity, LIBRARY_COMPONENT_VERSION, Library, PhotoFilter,
    PhotoId, QUICK_COLLECTION_NAME, SourceFile,
};
use rusqlite::Connection;

mod common;
use common::{DOWNGRADE_TO_V6, DOWNGRADE_TO_V7};

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-collections-{name}-{}-{}",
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

/// A catalog with `count` registered photos, in path order.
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

fn names(library: &Library, id: catalog_sqlite::CollectionId) -> Vec<String> {
    library
        .collection_photos(id, &PhotoFilter::default())
        .expect("photos")
        .into_iter()
        .map(|photo| photo.file_name)
        .collect()
}

#[test]
fn a_new_catalog_has_the_quick_collection() {
    let workspace = Workspace::new("quick");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let collections = library.collections().expect("collections");
    assert_eq!(collections.len(), 1);
    assert_eq!(collections[0].kind, CollectionKind::Quick);
    assert_eq!(collections[0].name, QUICK_COLLECTION_NAME);
    let quick = library.quick_collection().expect("quick");
    assert!(matches!(
        library.rename_collection(quick, "Other"),
        Err(CatalogError::InvalidCollection(_))
    ));
    assert!(matches!(
        library.delete_collection(quick),
        Err(CatalogError::InvalidCollection(_))
    ));
    assert!(matches!(
        library.create_collection(CollectionKind::Quick, "Second", None),
        Err(CatalogError::InvalidCollection(_))
    ));
}

#[test]
fn sets_hold_collections_with_unique_sibling_names() {
    let workspace = Workspace::new("tree");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let books = library
        .create_collection(CollectionKind::Set, "Books", None)
        .expect("set");
    let island = library
        .create_collection(CollectionKind::Collection, "Ærø", Some(books.id))
        .expect("collection");
    assert!(matches!(
        library.create_collection(CollectionKind::Collection, "ærø", Some(books.id)),
        Err(CatalogError::CollectionNameTaken(_))
    ));
    // The same name elsewhere is fine.
    library
        .create_collection(CollectionKind::Collection, "ærø", None)
        .expect("top-level namesake");
    // A collection cannot hold collections.
    assert!(matches!(
        library.create_collection(CollectionKind::Collection, "Inner", Some(island.id)),
        Err(CatalogError::InvalidCollection(_))
    ));
    assert!(matches!(
        library.create_collection(CollectionKind::Collection, "  ", None),
        Err(CatalogError::InvalidCollection(_))
    ));
    // Moving to the top level clashes with the namesake there.
    assert!(matches!(
        library.move_collection(island.id, None),
        Err(CatalogError::CollectionNameTaken(_))
    ));
    let clients = library
        .create_collection(CollectionKind::Set, "Clients", None)
        .expect("set");
    assert_eq!(
        library
            .move_collection(island.id, Some(clients.id))
            .expect("move"),
        Some(books.id)
    );
    // A set cannot move below itself.
    let inner = library
        .create_collection(CollectionKind::Set, "2025", Some(clients.id))
        .expect("inner set");
    assert!(matches!(
        library.move_collection(clients.id, Some(inner.id)),
        Err(CatalogError::InvalidCollection(_))
    ));
    assert!(matches!(
        library.move_collection(clients.id, Some(clients.id)),
        Err(CatalogError::InvalidCollection(_))
    ));
    assert_eq!(
        library
            .rename_collection(island.id, "Bornholm")
            .expect("rename"),
        "Ærø"
    );
    // Sidebar order: Quick, sets, then collections, naturally.
    let order: Vec<String> = library
        .collections()
        .expect("collections")
        .into_iter()
        .filter(|collection| collection.parent.is_none())
        .map(|collection| collection.name)
        .collect();
    assert_eq!(order, [QUICK_COLLECTION_NAME, "Books", "Clients", "ærø"]);
}

#[test]
fn membership_changes_report_what_changed_and_undo_restores_it() {
    let workspace = Workspace::new("members");
    let (mut library, ids) = catalog_with_photos(&workspace, 4);
    let rome = library
        .create_collection(CollectionKind::Collection, "Rome 2024", None)
        .expect("collection");
    assert_eq!(
        library.add_to_collection(rome.id, &ids[0..2]).expect("add"),
        ids[0..2]
    );
    // Adding members again changes nothing.
    assert_eq!(
        library.add_to_collection(rome.id, &ids[1..3]).expect("add"),
        ids[2..3]
    );
    assert_eq!(names(&library, rome.id), ["000.raf", "001.raf", "002.raf"]);
    let removed = library
        .remove_from_collection(rome.id, &[ids[1].clone(), ids[3].clone()])
        .expect("remove");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].photo, ids[1]);
    assert_eq!(names(&library, rome.id), ["000.raf", "002.raf"]);
    library
        .restore_memberships(rome.id, &removed)
        .expect("restore");
    assert_eq!(names(&library, rome.id), ["000.raf", "001.raf", "002.raf"]);
    assert_eq!(
        library.photo_collections(&ids[1]).expect("of photo"),
        [rome.id]
    );
    assert_eq!(
        library.collection_members(rome.id).expect("members").len(),
        3
    );
    // The photos themselves are untouched.
    assert_eq!(
        library
            .all_photos(&PhotoFilter::default())
            .expect("all")
            .len(),
        4
    );
    // Sets hold no photos of their own.
    let set = library
        .create_collection(CollectionKind::Set, "Books", None)
        .expect("set");
    assert!(matches!(
        library.add_to_collection(set.id, &ids[0..1]),
        Err(CatalogError::InvalidCollection(_))
    ));
}

#[test]
fn a_set_counts_and_shows_the_distinct_photos_below_it() {
    let workspace = Workspace::new("set");
    let (mut library, ids) = catalog_with_photos(&workspace, 4);
    let books = library
        .create_collection(CollectionKind::Set, "Books", None)
        .expect("set");
    let rome = library
        .create_collection(CollectionKind::Collection, "Rome", Some(books.id))
        .expect("rome");
    let year = library
        .create_collection(CollectionKind::Set, "2025", Some(books.id))
        .expect("inner");
    let iceland = library
        .create_collection(CollectionKind::Collection, "Iceland", Some(year.id))
        .expect("iceland");
    library.add_to_collection(rome.id, &ids[0..2]).expect("add");
    library
        .add_to_collection(iceland.id, &ids[1..3])
        .expect("add");
    let collections = library.collections().expect("collections");
    let count = |id| {
        collections
            .iter()
            .find(|collection| collection.id == id)
            .expect("listed")
            .photos
    };
    assert_eq!(count(books.id), 3);
    assert_eq!(count(year.id), 2);
    assert_eq!(count(rome.id), 2);
    assert_eq!(names(&library, books.id), ["000.raf", "001.raf", "002.raf"]);
    let filter = PhotoFilter {
        text: "002".to_owned(),
        ..PhotoFilter::default()
    };
    assert_eq!(
        library
            .collection_photos(books.id, &filter)
            .expect("filtered")
            .len(),
        1
    );
}

#[test]
fn deleting_a_set_takes_its_subtree_and_undo_puts_it_back() {
    let workspace = Workspace::new("delete");
    let (mut library, ids) = catalog_with_photos(&workspace, 3);
    let books = library
        .create_collection(CollectionKind::Set, "Books", None)
        .expect("set");
    let rome = library
        .create_collection(CollectionKind::Collection, "Rome", Some(books.id))
        .expect("rome");
    library.add_to_collection(rome.id, &ids).expect("add");
    let deleted = library.delete_collection(books.id).expect("delete");
    assert_eq!(deleted.collections(), 2);
    assert_eq!(deleted.id(), Some(books.id));
    assert_eq!(library.collections().expect("collections").len(), 1);
    assert!(library.photo_collections(&ids[0]).expect("of").is_empty());
    assert_eq!(
        library
            .all_photos(&PhotoFilter::default())
            .expect("all")
            .len(),
        3
    );
    library.restore_collections(&deleted).expect("restore");
    let restored = library.collection(rome.id).expect("query").expect("back");
    assert_eq!(restored.parent, Some(books.id));
    assert_eq!(restored.uuid, rome.uuid);
    assert_eq!(restored.photos, 3);
    // Ids are not reused after a delete.
    let deleted = library.delete_collection(books.id).expect("delete");
    let next = library
        .create_collection(CollectionKind::Collection, "Next", None)
        .expect("create");
    assert!(next.id > rome.id);
    library
        .restore_collections(&deleted)
        .expect("restore again");
}

/// Undoing New Collection… deletes it and redo restores this snapshot;
/// All Photos counts the catalog.
#[test]
fn a_snapshot_is_what_delete_would_take_without_taking_it() {
    let workspace = Workspace::new("snapshot");
    let (mut library, ids) = catalog_with_photos(&workspace, 3);
    assert_eq!(library.photo_count().expect("count"), 3);
    let books = library
        .create_collection(CollectionKind::Set, "Books", None)
        .expect("set");
    let rome = library
        .create_collection(CollectionKind::Collection, "Rome", Some(books.id))
        .expect("rome");
    library.add_to_collection(rome.id, &ids[..2]).expect("add");
    let snapshot = library.collection_snapshot(books.id).expect("snapshot");
    assert_eq!(snapshot.collections(), 2);
    assert_eq!(snapshot.id(), Some(books.id));
    assert_eq!(library.collections().expect("collections").len(), 3);
    assert_eq!(names(&library, rome.id).len(), 2, "nothing removed");
    library.delete_collection(books.id).expect("delete");
    library.restore_collections(&snapshot).expect("restore");
    assert_eq!(names(&library, rome.id), ["000.raf", "001.raf"]);
    assert_eq!(
        library.photo_count().expect("count"),
        3,
        "collections hold no copies"
    );
    let unknown = catalog_sqlite::CollectionId::from_catalog(rome.id.value() + 100);
    assert!(matches!(
        library.collection_snapshot(unknown),
        Err(CatalogError::UnknownCollection(id)) if id == unknown
    ));
}

#[test]
fn removing_a_photo_from_the_catalog_removes_its_memberships() {
    let workspace = Workspace::new("cascade");
    let (mut library, ids) = catalog_with_photos(&workspace, 2);
    let quick = library.quick_collection().expect("quick");
    library.add_to_collection(quick, &ids).expect("add");
    drop(library);
    let connection = Connection::open(workspace.catalog()).expect("raw");
    connection
        .pragma_update(None, "foreign_keys", true)
        .expect("fk");
    connection
        .execute("DELETE FROM photos WHERE id = ?1", [ids[0].as_str()])
        .expect("delete photo");
    drop(connection);
    let library = Library::open(&workspace.catalog()).expect("reopen");
    assert_eq!(library.collection_members(quick).expect("members").len(), 1);
}

/// Downgrades a catalog with `downgrade`, reopens it (migrating it to
/// the current version) and checks it gained an empty collection tree and
/// kept its photos, their culling and their place.
fn migrates_to_collections(name: &str, downgrade: &str, from: i64) {
    let workspace = Workspace::new(name);
    let (mut library, ids) = catalog_with_photos(&workspace, 2);
    library
        .set_rating(std::slice::from_ref(&ids[0]), 4)
        .expect("rate");
    let before = library
        .photos_under(&workspace.0.join("photos"), &PhotoFilter::default())
        .expect("before");
    drop(library);
    let raw = Connection::open(workspace.catalog()).expect("raw");
    raw.execute_batch(downgrade).expect("downgrade");
    let version: i64 = raw
        .query_row(
            "SELECT version FROM catalog_components WHERE component = 'library'",
            [],
            |row| row.get(0),
        )
        .expect("downgraded version");
    assert_eq!(version, from);
    let tables: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('collections', 'keywords')",
            [],
            |row| row.get(0),
        )
        .expect("tables");
    assert_eq!(tables, 0);
    drop(raw);

    let library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    assert_eq!(LIBRARY_COMPONENT_VERSION, 16);
    let collections = library.collections().expect("collections");
    assert_eq!(collections.len(), 1);
    assert_eq!(collections[0].kind, CollectionKind::Quick);
    let after = library
        .photos_under(&workspace.0.join("photos"), &PhotoFilter::default())
        .expect("after");
    assert_eq!(after, before);
    assert_eq!(after[0].culling.rating, 4);
    assert_eq!(
        library.all_photos(&PhotoFilter::default()).expect("all"),
        before
    );
    let raw = Connection::open(workspace.catalog()).expect("raw");
    let empty: i64 = raw
        .query_row(
            "SELECT (SELECT COUNT(*) FROM keywords) + (SELECT COUNT(*) FROM photo_keywords)
                  + (SELECT COUNT(*) FROM lightroom_items)
                  + (SELECT COUNT(*) FROM photos WHERE keywords_origin <> 'file')",
            [],
            |row| row.get(0),
        )
        .expect("keyword tables");
    assert_eq!(empty, 0);
    // The new tables' foreign keys point at the rebuilt v7 tables.
    let problems: i64 = raw
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .expect("foreign keys");
    assert_eq!(problems, 0);
}

#[test]
fn a_library_v7_catalog_gains_collections_and_keeps_its_photos() {
    migrates_to_collections("v7", DOWNGRADE_TO_V7, 7);
}

#[test]
fn a_library_v6_catalog_gains_volumes_then_collections() {
    migrates_to_collections("v6", DOWNGRADE_TO_V6, 6);
}
