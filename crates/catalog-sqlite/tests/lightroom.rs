use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    CacheEntry, ColorLabel, Culling, FileIdentity, Flag, ImportState, IndexState,
    LIBRARY_COMPONENT_VERSION, Library, LightroomImage, LightroomImport, LightroomPhoto, PhotoId,
    PreviewKind, PreviewOrigin, ScanOutcome, SourceFile,
};
use photo_metadata::DescriptiveEdits;

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-lightroom-{name}-{}-{}",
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

    fn source(&self, name: &str) -> PathBuf {
        let path = self.0.join("photos").join(name);
        fs::write(&path, b"raw").expect("source");
        path
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn image(id: i64, path: &std::path::Path) -> LightroomImage {
    LightroomImage {
        image_id: id,
        image_uuid: format!("UUID-{id}"),
        lightroom_path: path.display().to_string(),
        keyword_paths: vec!["Places|Denmark".to_owned()],
        collections: vec!["Trips/Copenhagen".to_owned()],
    }
}

fn import(workspace: &Workspace) -> LightroomImport {
    LightroomImport {
        catalog_path: workspace.0.join("Old.lrcat"),
        catalog_id: Some("store-1".to_owned()),
        policy: "fill-empty".to_owned(),
        summary_json: "{}".to_owned(),
    }
}

fn picked(rating: u8) -> Culling {
    Culling {
        flag: Flag::Picked,
        rating,
        color_label: ColorLabel::Red,
        reviewed: true,
    }
}

#[test]
fn import_creates_links_and_undoes_in_one_step() {
    let workspace = Workspace::new("import");
    let known = workspace.source("known.raf");
    let fresh = workspace.source("fresh.raf");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library
        .open_root(&workspace.0.join("photos"))
        .expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let registered = library
        .register(
            scan,
            &[SourceFile {
                path: known.clone(),
                identity: FileIdentity {
                    byte_size: 3,
                    modified_ns: 1,
                    change_token: "a".to_owned(),
                },
            }],
        )
        .expect("register");
    let known_id = registered[0].photo.id.clone();
    library
        .set_rating(std::slice::from_ref(&known_id), 2)
        .expect("rate");

    let states = library
        .photo_states(&[known.clone(), fresh.clone()])
        .expect("states");
    assert_eq!(states[0].as_ref().expect("known").1.culling.rating, 2);
    assert!(states[1].is_none());

    let photos = [
        LightroomPhoto {
            path: known.clone(),
            image: image(10, &known),
        },
        LightroomPhoto {
            path: fresh.clone(),
            image: image(11, &fresh),
        },
    ];
    let mut seen = Vec::new();
    let outcome = library
        .import_lightroom(&import(&workspace), &photos, |index, current| {
            seen.push((index, current.culling.rating));
            ImportState {
                culling: picked(if index == 0 {
                    current.culling.rating
                } else {
                    4
                }),
                edits: DescriptiveEdits {
                    title: Some(format!("Title {index}")),
                    ..DescriptiveEdits::default()
                },
            }
        })
        .expect("import");
    assert_eq!(seen, vec![(0, 2), (1, 0)]);
    assert_eq!(outcome.created.len(), 1);
    assert_eq!(outcome.linked.len(), 2);
    assert_eq!(outcome.changes.len(), 2);

    let created = library
        .photo(&outcome.created[0])
        .expect("query")
        .expect("created");
    assert_eq!(created.path, fresh);
    assert_eq!(created.index_state, IndexState::Pending);
    assert_eq!(created.culling, picked(4));
    let known_after = library.photo(&known_id).expect("query").expect("known");
    assert_eq!(known_after.culling, picked(2));

    let links = library.lightroom_links(&known_id).expect("links");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].image, image(10, &known));
    assert_eq!(links[0].import, outcome.import);
    let records = library.lightroom_imports().expect("imports");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].linked, 2);
    assert_eq!(records[0].undone_unix_ms, None);

    // The next scan adopts the created row and keeps its id and culling.
    let scan = library.begin_scan(root.id).expect("scan");
    let registered = library
        .register(
            scan,
            &[SourceFile {
                path: fresh.clone(),
                identity: FileIdentity {
                    byte_size: 3,
                    modified_ns: 2,
                    change_token: "b".to_owned(),
                },
            }],
        )
        .expect("register");
    assert_eq!(registered[0].photo.id, outcome.created[0]);
    assert!(registered[0].needs_index);
    assert_eq!(registered[0].photo.culling, picked(4));
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");

    let before: Vec<_> = outcome
        .changes
        .iter()
        .map(|change| (change.id.clone(), change.before.clone()))
        .collect();
    library
        .restore_lightroom_import(outcome.import, true, &before)
        .expect("undo");
    let known_undone = library.photo(&known_id).expect("query").expect("known");
    assert_eq!(known_undone.culling.rating, 2);
    assert_eq!(known_undone.culling.flag, Flag::Unflagged);
    assert!(
        known_undone
            .descriptive
            .is_none_or(|d| d.edits().is_empty())
    );
    let fresh_undone = library
        .photo(&outcome.created[0])
        .expect("query")
        .expect("fresh");
    assert_eq!(fresh_undone.culling, Culling::default());
    assert!(
        library.lightroom_imports().expect("imports")[0]
            .undone_unix_ms
            .is_some()
    );
    assert_eq!(library.lightroom_links(&known_id).expect("links").len(), 1);

    let after: Vec<_> = outcome
        .changes
        .iter()
        .map(|change| (change.id.clone(), change.after.clone()))
        .collect();
    library
        .restore_lightroom_import(outcome.import, false, &after)
        .expect("redo");
    assert_eq!(
        library
            .photo(&known_id)
            .expect("query")
            .expect("known")
            .culling,
        picked(2)
    );
    assert!(
        library.lightroom_imports().expect("imports")[0]
            .undone_unix_ms
            .is_none()
    );
}

#[test]
fn reimport_replaces_the_link_and_unchanged_photos_are_not_rewritten() {
    let workspace = Workspace::new("reimport");
    let path = workspace.source("a.raf");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let photos = [LightroomPhoto {
        path: path.clone(),
        image: image(1, &path),
    }];
    let first = library
        .import_lightroom(&import(&workspace), &photos, |_, current| ImportState {
            culling: current.culling,
            edits: current.edits.clone(),
        })
        .expect("first");
    assert_eq!(first.created.len(), 1);
    assert!(first.changes.is_empty());

    let mut moved = image(2, &path);
    moved.collections.clear();
    let second = library
        .import_lightroom(
            &import(&workspace),
            &[LightroomPhoto {
                path: path.clone(),
                image: moved.clone(),
            }],
            |_, current| ImportState {
                culling: current.culling,
                edits: current.edits.clone(),
            },
        )
        .expect("second");
    assert!(second.created.is_empty());
    let links = library.lightroom_links(&first.created[0]).expect("links");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].image, moved);
    assert_eq!(links[0].import, second.import);
    let records = library.lightroom_imports().expect("imports");
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].id, second.import);
    assert_eq!(records[1].linked, 0);
}

#[test]
fn invalid_rating_rolls_back_the_whole_import() {
    let workspace = Workspace::new("rollback");
    let path = workspace.source("a.raf");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let photos = [LightroomPhoto {
        path: path.clone(),
        image: image(1, &path),
    }];
    let error = library.import_lightroom(&import(&workspace), &photos, |_, _| ImportState {
        culling: picked(6),
        edits: DescriptiveEdits::default(),
    });
    assert!(error.is_err());
    assert!(library.lightroom_imports().expect("imports").is_empty());
    assert!(
        library
            .photo_states(&[path])
            .expect("states")
            .iter()
            .all(Option::is_none)
    );
    assert_eq!(LIBRARY_COMPONENT_VERSION, 8);
}

#[test]
fn a_library_v4_catalog_gains_the_lightroom_tables_and_keeps_culling() {
    let workspace = Workspace::new("v4");
    let path = workspace.source("a.raf");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library
        .open_root(&workspace.0.join("photos"))
        .expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let id = library
        .register(
            scan,
            &[SourceFile {
                path: path.clone(),
                identity: FileIdentity {
                    byte_size: 3,
                    modified_ns: 1,
                    change_token: "a".to_owned(),
                },
            }],
        )
        .expect("register")[0]
        .photo
        .id
        .clone();
    library
        .set_rating(std::slice::from_ref(&id), 3)
        .expect("rate");
    drop(library);
    rusqlite::Connection::open(workspace.catalog())
        .expect("raw")
        .execute_batch(
            "DROP TABLE lightroom_links;
             DROP TABLE lightroom_imports;
             DROP TABLE lightroom_items;
             DROP TABLE photo_keywords;
             DROP TABLE keywords;
             DROP TABLE collection_photos;
             DROP TABLE collections;
             ALTER TABLE photos DROP COLUMN keywords_origin;
             UPDATE catalog_components SET version = 4 WHERE component = 'library';",
        )
        .expect("downgrade");

    let mut library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    assert_eq!(
        library
            .photo(&id)
            .expect("query")
            .expect("photo")
            .culling
            .rating,
        3
    );
    assert!(library.lightroom_imports().expect("imports").is_empty());
    library
        .import_lightroom(
            &import(&workspace),
            &[LightroomPhoto {
                path: path.clone(),
                image: image(1, &path),
            }],
            |_, current| ImportState {
                culling: current.culling,
                edits: current.edits.clone(),
            },
        )
        .expect("import");
    assert_eq!(library.lightroom_links(&id).expect("links").len(), 1);
}

fn registered(library: &mut Library, workspace: &Workspace, name: &str) -> PhotoId {
    let path = workspace.source(name);
    let root = library
        .open_root(&workspace.0.join("photos"))
        .expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    library
        .register(
            scan,
            &[SourceFile {
                path,
                identity: FileIdentity {
                    byte_size: 3,
                    modified_ns: 1,
                    change_token: name.to_owned(),
                },
            }],
        )
        .expect("register")[0]
        .photo
        .id
        .clone()
}

fn reference(key: &str) -> CacheEntry {
    CacheEntry {
        kind: PreviewKind::Reference,
        cache_key: key.to_owned(),
        pipeline_version: 1,
        origin: PreviewOrigin::Lightroom,
        width: 960,
        height: 1440,
        byte_size: 4321,
        source_fingerprint: "PREVIEW-UUID-digest".to_owned(),
        edit_revision: None,
    }
}

#[test]
fn a_reference_is_cached_per_photo_beside_its_thumbnail() {
    let workspace = Workspace::new("reference");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let id = registered(&mut library, &workspace, "a.raf");
    assert_eq!(library.reference(&id).expect("reference"), None);
    library
        .set_reference(&id, &reference("first"))
        .expect("set reference");
    library
        .set_reference(&id, &reference("second"))
        .expect("replace reference");
    assert_eq!(
        library.reference(&id).expect("reference"),
        Some(reference("second"))
    );
    // A reference is not the grid's thumbnail.
    let photo = library.photo(&id).expect("query").expect("photo");
    assert_eq!(photo.thumbnail, None);
    // Only a Lightroom reference is accepted.
    let mut thumbnail = reference("thumbnail");
    thumbnail.kind = PreviewKind::Thumbnail;
    assert!(library.set_reference(&id, &thumbnail).is_err());
    let mut developed = reference("developed");
    developed.origin = PreviewOrigin::Developed;
    assert!(library.set_reference(&id, &developed).is_err());
}

#[test]
fn a_library_v5_catalog_keeps_its_cached_previews_and_takes_references() {
    let workspace = Workspace::new("v5");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let id = registered(&mut library, &workspace, "a.raf");
    drop(library);
    // Back to the v5 table, with a thumbnail row in it.
    rusqlite::Connection::open(workspace.catalog())
        .expect("raw")
        .execute_batch(&format!(
            "DROP TABLE preview_cache;
             CREATE TABLE preview_cache (
                 photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
                 kind TEXT NOT NULL CHECK (kind IN ('thumbnail', 'preview')),
                 cache_key TEXT NOT NULL,
                 pipeline_version INTEGER NOT NULL CHECK (pipeline_version >= 1),
                 origin TEXT NOT NULL CHECK (origin IN ('embedded', 'developed')),
                 encoding TEXT NOT NULL CHECK (encoding IN ('jpeg')),
                 width INTEGER NOT NULL CHECK (width > 0),
                 height INTEGER NOT NULL CHECK (height > 0),
                 byte_size INTEGER NOT NULL CHECK (byte_size >= 0),
                 source_fingerprint TEXT NOT NULL,
                 edit_revision TEXT,
                 created_unix_ms INTEGER NOT NULL,
                 PRIMARY KEY (photo_id, kind)
             ) WITHOUT ROWID;
             INSERT INTO preview_cache VALUES
                 ('{id}', 'thumbnail', 'thumb', 1, 'embedded', 'jpeg', 512, 341, 999, 'fp', NULL, 1);
             DROP TABLE lightroom_items;
             DROP TABLE photo_keywords;
             DROP TABLE keywords;
             DROP TABLE collection_photos;
             DROP TABLE collections;
             ALTER TABLE photos DROP COLUMN keywords_origin;
             UPDATE catalog_components SET version = 5 WHERE component = 'library';",
            id = id.as_str()
        ))
        .expect("downgrade");

    let mut library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    let photo = library.photo(&id).expect("query").expect("photo");
    let thumbnail = photo.thumbnail.expect("the thumbnail row is kept");
    assert_eq!(
        (
            thumbnail.cache_key.as_str(),
            thumbnail.width,
            thumbnail.byte_size
        ),
        ("thumb", 512, 999)
    );
    library
        .set_reference(&id, &reference("ref"))
        .expect("a v6 catalog takes references");
    assert_eq!(
        library.reference(&id).expect("reference"),
        Some(reference("ref"))
    );
}
