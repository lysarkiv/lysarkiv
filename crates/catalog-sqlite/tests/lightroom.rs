mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    BackfillCatalog, BackfillPhoto, CacheEntry, CollectionKind, ColorLabel, Culling,
    DEVELOP_IMPORT_LABEL, DevelopImport, EditCatalog, FileIdentity, Flag, ImportDecision,
    ImportState, IndexState, KeywordFlags, KeywordRef, KeywordTarget, LIBRARY_COMPONENT_VERSION,
    Library, LightroomImage, LightroomImport, LightroomPhoto, LightroomTree, LinkedPath, PhotoId,
    PreviewKind, PreviewOrigin, ScanOutcome, SourceFile, TreeCollection, TreeKeyword,
};
use common::DOWNGRADE_TO_V6;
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
        keywords: vec![LinkedPath::new(
            vec!["Places".to_owned(), "Denmark".to_owned()],
            Some(5),
        )],
        collections: vec![LinkedPath::new(
            vec!["Trips".to_owned(), "S/H".to_owned()],
            Some(7),
        )],
        legacy: false,
    }
}

fn decision(state: ImportState) -> ImportDecision {
    ImportDecision {
        state,
        keywords: None,
        develop: None,
    }
}

fn import(workspace: &Workspace) -> LightroomImport {
    LightroomImport {
        catalog_path: workspace.0.join("Old.lrcat"),
        catalog_id: Some("store-1".to_owned()),
        policy: "fill-empty".to_owned(),
        summary_json: "{}".to_owned(),
        roots: Vec::new(),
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
            collections: Vec::new(),
            copies: Vec::new(),
        },
        LightroomPhoto {
            path: fresh.clone(),
            image: image(11, &fresh),
            collections: Vec::new(),
            copies: Vec::new(),
        },
    ];
    let mut seen = Vec::new();
    let outcome = library
        .import_lightroom(
            &import(&workspace),
            &LightroomTree::default(),
            &photos,
            |index, current| {
                seen.push((index, current.culling.rating));
                decision(ImportState {
                    culling: picked(if index == 0 {
                        current.culling.rating
                    } else {
                        4
                    }),
                    edits: DescriptiveEdits {
                        title: Some(format!("Title {index}")),
                        ..DescriptiveEdits::default()
                    },
                })
            },
        )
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
        .restore_lightroom_import(outcome.import, true, &before, &outcome.tree, &[])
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
        .restore_lightroom_import(outcome.import, false, &after, &outcome.tree, &[])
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
        collections: Vec::new(),
        copies: Vec::new(),
    }];
    let first = library
        .import_lightroom(
            &import(&workspace),
            &LightroomTree::default(),
            &photos,
            |_, current| {
                decision(ImportState {
                    culling: current.culling,
                    edits: current.edits.clone(),
                })
            },
        )
        .expect("first");
    assert_eq!(first.created.len(), 1);
    assert!(first.changes.is_empty());

    let mut moved = image(2, &path);
    moved.collections.clear();
    let second = library
        .import_lightroom(
            &import(&workspace),
            &LightroomTree::default(),
            &[LightroomPhoto {
                path: path.clone(),
                image: moved.clone(),
                collections: Vec::new(),
                copies: Vec::new(),
            }],
            |_, current| {
                decision(ImportState {
                    culling: current.culling,
                    edits: current.edits.clone(),
                })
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
        collections: Vec::new(),
        copies: Vec::new(),
    }];
    let error = library.import_lightroom(
        &import(&workspace),
        &LightroomTree::default(),
        &photos,
        |_, _| {
            decision(ImportState {
                culling: picked(6),
                edits: DescriptiveEdits::default(),
            })
        },
    );
    assert!(error.is_err());
    assert!(library.lightroom_imports().expect("imports").is_empty());
    assert!(
        library
            .photo_states(&[path])
            .expect("states")
            .iter()
            .all(Option::is_none)
    );
    assert_eq!(LIBRARY_COMPONENT_VERSION, 18);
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
        .execute_batch(&format!(
            "{DOWNGRADE_TO_V6}
             DROP TABLE lightroom_links;
             DROP TABLE lightroom_imports;
             UPDATE catalog_components SET version = 4 WHERE component = 'library';"
        ))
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
            &LightroomTree::default(),
            &[LightroomPhoto {
                path: path.clone(),
                image: image(1, &path),
                collections: Vec::new(),
                copies: Vec::new(),
            }],
            |_, current| {
                decision(ImportState {
                    culling: current.culling,
                    edits: current.edits.clone(),
                })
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
        storage: catalog_sqlite::Storage::Cache,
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
            "{DOWNGRADE_TO_V6}
             DROP TABLE preview_cache;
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

fn tree_keyword(parent: Option<usize>, name: &str, item: &str) -> TreeKeyword {
    TreeKeyword {
        parent,
        name: name.to_owned(),
        item: item.to_owned(),
        synonyms: Vec::new(),
        flags: None,
    }
}

fn tree_collection(parent: Option<usize>, name: &str, item: &str, set: bool) -> TreeCollection {
    TreeCollection {
        parent,
        name: name.to_owned(),
        item: item.to_owned(),
        set,
        rules: None,
    }
}

fn names(library: &Library, photo: &PhotoId) -> Vec<String> {
    let tree = library.keyword_tree().expect("tree");
    let mut names: Vec<String> = library
        .photo_keywords(std::slice::from_ref(photo))
        .expect("keywords")[0]
        .2
        .iter()
        .map(|id| tree.shown_path(*id))
        .collect();
    names.sort();
    names
}

#[test]
fn the_tree_is_placed_merged_by_path_and_undone_unless_used_since() {
    let workspace = Workspace::new("tree");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let photo = registered(&mut library, &workspace, "a.raf");
    let other = registered(&mut library, &workspace, "b.raf");
    // Flat copies the tree's path replaces, and a collection named like
    // Lightroom's set.
    let (flat, _) = library
        .assign_keywords(
            std::slice::from_ref(&photo),
            &[
                KeywordTarget::Path(vec!["Places".to_owned()]),
                KeywordTarget::Path(vec!["Denmark".to_owned()]),
                KeywordTarget::Path(vec!["Holiday".to_owned()]),
            ],
            &[],
        )
        .expect("assign");
    assert!(!flat.is_empty());
    let mine = library
        .create_collection(CollectionKind::Collection, "Trips", None)
        .expect("collection");
    let tree = LightroomTree {
        keywords: vec![
            tree_keyword(None, "Places", "41"),
            TreeKeyword {
                synonyms: vec!["Danmark".to_owned()],
                flags: Some(KeywordFlags {
                    export: false,
                    export_parents: true,
                    export_synonyms: true,
                }),
                ..tree_keyword(Some(0), "Denmark", "42")
            },
        ],
        collections: vec![
            tree_collection(None, "Trips", "50", true),
            tree_collection(Some(0), "Copenhagen", "51", false),
            tree_collection(Some(0), "Empty", "55", false),
        ],
    };
    let tree_before = library.keyword_tree().expect("tree");
    let holiday = tree_before.find_path(&["Holiday"]).expect("holiday");
    let preview = library
        .preview_lightroom_tree(
            &workspace.0.join("Old.lrcat"),
            &tree,
            &[(Some(photo.clone()), vec![1]), (None, vec![1, 2])],
        )
        .expect("preview");
    assert_eq!(preview.keywords_created, 1, "Places is reused");
    assert_eq!(preview.sets_created, 1);
    assert_eq!(preview.collections_created, 2);
    assert_eq!(preview.collections_renamed, 1, "Trips (Lightroom)");
    assert_eq!(preview.memberships_added, 3);
    assert_eq!(
        library.keyword_tree().expect("tree").len(),
        3,
        "rolled back"
    );

    let photos = [LightroomPhoto {
        path: workspace.0.join("photos/a.raf"),
        image: image(1, &workspace.0.join("photos/a.raf")),
        collections: vec![1],
        copies: Vec::new(),
    }];
    let outcome = library
        .import_lightroom(&import(&workspace), &tree, &photos, |_, current| {
            ImportDecision {
                state: ImportState {
                    culling: current.culling,
                    edits: current.edits.clone(),
                },
                keywords: Some(vec![KeywordRef::Tree(1), KeywordRef::Existing(holiday)]),
                develop: None,
            }
        })
        .expect("import");
    let counts = outcome.tree.counts();
    assert_eq!(counts.keywords_created, 1);
    assert_eq!(counts.keywords_reused, 1);
    assert_eq!(counts.keywords_deleted, 1, "the flat Denmark");
    assert_eq!(counts.memberships_added, 1);
    assert_eq!(names(&library, &photo), vec!["Holiday", "Places › Denmark"]);
    let keywords = library.keyword_tree().expect("tree");
    let denmark = keywords.find_path(&["Places", "Denmark"]).expect("path");
    let denmark = keywords.get(denmark).expect("keyword");
    assert_eq!(denmark.synonyms, vec!["Danmark"]);
    assert!(!denmark.export);
    assert!(keywords.find_path(&["Denmark"]).is_none());
    let collections = library.collections().expect("collections");
    let set = collections
        .iter()
        .find(|collection| collection.name == "Trips (Lightroom)")
        .expect("renamed set");
    assert_eq!(set.kind, CollectionKind::Set);
    let empty = collections
        .iter()
        .find(|collection| collection.name == "Empty")
        .expect("empty collection");
    assert_eq!(empty.parent, Some(set.id));
    let items = library
        .lightroom_items(&workspace.0.join("Old.lrcat"))
        .expect("items");
    assert_eq!(items.len(), 5);

    // Used since: a photo added to Empty by hand keeps it and its set.
    library
        .add_to_collection(empty.id, std::slice::from_ref(&other))
        .expect("add");
    let kept = library
        .restore_lightroom_import(outcome.import, true, &[], &outcome.tree, &[])
        .expect("undo");
    assert_eq!(kept.kept_collections, 2);
    assert_eq!(kept.kept_keywords, 0);
    assert_eq!(
        names(&library, &photo),
        vec!["Denmark", "Holiday", "Places"]
    );
    let collections = library.collections().expect("collections");
    assert!(collections.iter().any(|c| c.name == "Empty"));
    assert!(!collections.iter().any(|c| c.name == "Copenhagen"));
    assert!(collections.iter().any(|c| c.id == mine.id));
    assert!(
        library
            .lightroom_items(&workspace.0.join("Old.lrcat"))
            .expect("items")
            .is_empty()
    );

    library
        .restore_lightroom_import(outcome.import, false, &[], &outcome.tree, &[])
        .expect("redo");
    assert_eq!(names(&library, &photo), vec!["Holiday", "Places › Denmark"]);
    assert!(
        library
            .collections()
            .expect("collections")
            .iter()
            .any(|c| c.name == "Copenhagen")
    );

    // A second import with the same tree finds everything again.
    let again = library
        .import_lightroom(&import(&workspace), &tree, &photos, |_, current| {
            decision(ImportState {
                culling: current.culling,
                edits: current.edits.clone(),
            })
        })
        .expect("again");
    let counts = again.tree.counts();
    assert_eq!(
        (
            counts.keywords_created,
            counts.collections_created,
            counts.sets_created
        ),
        (0, 0, 0)
    );
    assert_eq!(counts.memberships_added, 0);
}

#[test]
fn links_in_the_first_form_are_read_and_rewritten_by_the_backfill() {
    let workspace = Workspace::new("legacy");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let photo = registered(&mut library, &workspace, "a.raf");
    let path = workspace.0.join("photos/a.raf");
    let outcome = library
        .import_lightroom(
            &import(&workspace),
            &LightroomTree::default(),
            &[LightroomPhoto {
                path: path.clone(),
                image: image(1, &path),
                collections: Vec::new(),
                copies: Vec::new(),
            }],
            |_, current| {
                decision(ImportState {
                    culling: current.culling,
                    edits: current.edits.clone(),
                })
            },
        )
        .expect("import");
    assert!(library.legacy_lightroom_links().expect("legacy").is_empty());
    drop(library);
    rusqlite::Connection::open(workspace.catalog())
        .expect("raw")
        .execute(
            "UPDATE lightroom_links SET keyword_paths_json = '[\"Places|Denmark\"]',
                 collections_json = '[\"Quick Collection\",\"Trips/S/H\"]'",
            [],
        )
        .expect("legacy form");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let legacy = library.legacy_lightroom_links().expect("legacy");
    assert_eq!(legacy.len(), 1);
    let link = &legacy[0].1;
    assert!(link.image.legacy);
    assert_eq!(link.image.keywords[0].path, vec!["Places", "Denmark"]);
    assert_eq!(link.image.collections[1].path, vec!["Trips", "S", "H"]);
    assert_eq!(link.image.collections[1].id, None);

    let catalogs = [BackfillCatalog {
        catalog_path: link.catalog_path.clone(),
        tree: LightroomTree {
            keywords: vec![tree_keyword(None, "Places", "41")],
            collections: vec![tree_collection(
                None,
                "Quick Collection (Lightroom)",
                "52",
                false,
            )],
        },
        photos: vec![BackfillPhoto {
            photo: photo.clone(),
            collections: vec![0],
            keywords_stored: image(1, &path).keywords,
            collections_stored: image(1, &path).collections,
        }],
    }];
    let dry = library
        .backfill_lightroom(&catalogs, false, |_, _, _| Some(vec![KeywordRef::Tree(0)]))
        .expect("dry run");
    assert_eq!(dry.counts().memberships_added, 1);
    assert_eq!(library.legacy_lightroom_links().expect("legacy").len(), 1);
    assert!(names(&library, &photo).is_empty(), "rolled back");

    let change = library
        .backfill_lightroom(&catalogs, true, |_, _, _| Some(vec![KeywordRef::Tree(0)]))
        .expect("backfill");
    assert!(library.legacy_lightroom_links().expect("legacy").is_empty());
    assert_eq!(names(&library, &photo), vec!["Places"]);
    assert_eq!(
        library.lightroom_links(&photo).expect("links")[0].image,
        image(1, &path)
    );
    library
        .restore_lightroom_backfill(&change, true)
        .expect("undo");
    assert_eq!(library.legacy_lightroom_links().expect("legacy").len(), 1);
    assert!(names(&library, &photo).is_empty());
    assert!(library.keyword_tree().expect("tree").is_empty());

    // Links of an undone import are left alone.
    library
        .restore_lightroom_import(outcome.import, true, &[], &outcome.tree, &[])
        .expect("undo import");
    assert!(library.legacy_lightroom_links().expect("legacy").is_empty());
}

#[test]
fn develop_settings_import_as_one_step_with_their_report() {
    let workspace = Workspace::new("develop");
    let edited = workspace.source("edited.raf");
    let fresh = workspace.source("fresh.raf");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let edited_id = edits.photo_for_source(&edited).expect("photo");
    let mut document = edits.load(&edited_id).expect("load");
    let mut mine = document.committed().adjustments.clone();
    mine.light.exposure_ev = 0.7;
    assert!(document.apply_adjustments(mine.clone(), "Exposure"));
    edits.save(&edited_id, &document).expect("save");

    let states = library
        .photo_states(&[edited.clone(), fresh.clone()])
        .expect("states");
    assert!(states[0].as_ref().expect("edited").1.developed);
    assert!(states[1].is_none());

    let photos: Vec<LightroomPhoto> = [&edited, &fresh]
        .iter()
        .enumerate()
        .map(|(index, path)| LightroomPhoto {
            path: (*path).clone(),
            image: image(20 + index as i64, path),
            collections: Vec::new(),
            copies: Vec::new(),
        })
        .collect();
    let mut theirs = develop_settings::Adjustments::default();
    theirs.light.exposure_ev = -0.3;
    theirs.geometry.straighten_degrees = 2.0;
    let mut seen = Vec::new();
    let outcome = library
        .import_lightroom(
            &import(&workspace),
            &catalog_sqlite::LightroomTree::default(),
            &photos,
            |index, current| {
                seen.push(current.developed);
                ImportDecision {
                    state: ImportState {
                        culling: current.culling,
                        edits: current.edits.clone(),
                    },
                    keywords: None,
                    // Only the photos not edited here.
                    develop: (!current.developed).then(|| DevelopImport {
                        adjustments: theirs.clone(),
                        report_json: format!("{{\"photo\":{index}}}"),
                    }),
                }
            },
        )
        .expect("import");
    assert_eq!(seen, [true, false]);
    let [member] = outcome.develop.as_slice() else {
        panic!("one develop step: {:?}", outcome.develop);
    };
    let fresh_id = member.photo.clone();
    assert!(outcome.changed_photos().contains(&fresh_id));

    let edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let imported = edits.load(&fresh_id).expect("load");
    assert_eq!(imported.committed().adjustments, theirs);
    assert_eq!(
        imported
            .history()
            .entries()
            .last()
            .map(|entry| entry.label.as_str()),
        Some(DEVELOP_IMPORT_LABEL)
    );
    assert_eq!(
        edits
            .load(&edited_id)
            .expect("load")
            .committed()
            .adjustments,
        mine,
        "an edited photo keeps its develop"
    );
    let report = library
        .lightroom_develop_report(&fresh_id)
        .expect("report")
        .expect("a report");
    assert_eq!(report.report_json, "{\"photo\":1}");
    assert_eq!(report.import, outcome.import);
    assert_eq!(report.delta_e, None);
    assert_eq!(
        library.lightroom_develop_unmeasured().expect("unmeasured"),
        std::slice::from_ref(&fresh_id),
        "still to measure"
    );
    assert!(
        library
            .lightroom_develop_report(&edited_id)
            .expect("report")
            .is_none()
    );
    library
        .set_lightroom_develop_delta_e(&fresh_id, outcome.import, 3.25)
        .expect("delta E")
        .then_some(())
        .expect("stored");
    assert_eq!(
        library
            .lightroom_develop_report(&fresh_id)
            .expect("report")
            .expect("report")
            .delta_e,
        Some(3.25)
    );
    assert!(
        library
            .lightroom_develop_unmeasured()
            .expect("unmeasured")
            .is_empty()
    );
    assert_eq!(
        library
            .lightroom_develop_photos(outcome.import)
            .expect("photos"),
        std::slice::from_ref(&fresh_id)
    );
    assert_eq!(
        library
            .lightroom_develop_delta_e(outcome.import)
            .expect("mean"),
        catalog_sqlite::DevelopDeltaE {
            photos: 1,
            measured: 1,
            mean: Some(3.25)
        }
    );

    // Undone and redone with the import, as one step.
    library
        .restore_lightroom_import(outcome.import, true, &[], &outcome.tree, &outcome.develop)
        .expect("undo");
    assert_eq!(
        edits.load(&fresh_id).expect("load").committed().adjustments,
        develop_settings::Adjustments::default()
    );
    assert!(
        library
            .lightroom_develop_report(&fresh_id)
            .expect("report")
            .is_none()
    );
    library
        .restore_lightroom_import(outcome.import, false, &[], &outcome.tree, &outcome.develop)
        .expect("redo");
    assert_eq!(
        edits.load(&fresh_id).expect("load").committed().adjustments,
        theirs
    );
    assert_eq!(
        library
            .lightroom_develop_report(&fresh_id)
            .expect("report")
            .expect("report")
            .delta_e,
        Some(3.25)
    );

    // Removing the photo from the catalog takes its report with it, and
    // undoing the removal brings it back (#316).
    let removed = library
        .remove_photos_keeping_files_out(std::slice::from_ref(&fresh_id), &[])
        .expect("remove");
    assert!(
        library
            .lightroom_develop_report(&fresh_id)
            .expect("report")
            .is_none()
    );
    let restored = library.restore_removed(&removed).expect("undo the removal");
    assert!(restored.conflicts.is_empty());
    assert_eq!(
        library
            .lightroom_develop_report(&fresh_id)
            .expect("report")
            .expect("report back")
            .delta_e,
        Some(3.25)
    );

    // Overwriting an edited photo is one more step of its history.
    let outcome = library
        .import_lightroom(
            &import(&workspace),
            &catalog_sqlite::LightroomTree::default(),
            &photos[..1],
            |_, current| ImportDecision {
                state: ImportState {
                    culling: current.culling,
                    edits: current.edits.clone(),
                },
                keywords: None,
                develop: Some(DevelopImport {
                    adjustments: theirs.clone(),
                    report_json: "{}".to_owned(),
                }),
            },
        )
        .expect("overwrite");
    assert_eq!(outcome.develop.len(), 1);
    assert_eq!(
        library.lightroom_develop_unmeasured().expect("unmeasured"),
        std::slice::from_ref(&edited_id),
        "the measured photo stays measured"
    );
    assert_eq!(
        edits
            .load(&edited_id)
            .expect("load")
            .committed()
            .adjustments,
        theirs
    );
    library
        .restore_lightroom_import(outcome.import, true, &[], &outcome.tree, &outcome.develop)
        .expect("undo overwrite");
    assert!(
        library
            .lightroom_develop_unmeasured()
            .expect("unmeasured")
            .is_empty(),
        "an undone import has nothing to measure"
    );
    assert_eq!(
        edits
            .load(&edited_id)
            .expect("load")
            .committed()
            .adjustments,
        mine
    );
}
