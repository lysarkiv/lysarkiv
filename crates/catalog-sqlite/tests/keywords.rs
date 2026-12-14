//! The keyword tree (#228, step 2): migration, ownership, the tree's
//! operations and their undo, counts and filtering.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    CatalogError, FileIdentity, IndexOutcome, IndexedPhoto, KeywordEdit, KeywordId, KeywordTarget,
    KeywordTree, KeywordsOrigin, LIBRARY_COMPONENT_VERSION, Library, PhotoFilter, PhotoId,
    PhotoMetadata, ScanOutcome, SourceFile,
};
use photo_metadata::{Descriptive, DescriptiveEdits, EditField, PhotoDetails};
use rusqlite::{Connection, params};

mod common;
use common::DOWNGRADE_TO_V8;

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-keywords-{name}-{}-{}",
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

fn identity(index: usize, generation: i64) -> FileIdentity {
    FileIdentity {
        byte_size: 3,
        modified_ns: index as i64 + generation * 1000,
        change_token: format!("c{index}-{generation}"),
    }
}

/// A catalog with `count` registered photos, in path order.
fn catalog_with_photos(workspace: &Workspace, count: usize) -> (Library, Vec<PhotoId>) {
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.photos()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let files: Vec<SourceFile> = (0..count)
        .map(|index| {
            let path = workspace.photos().join(format!("{index:03}.raf"));
            fs::write(&path, b"raw").expect("source");
            SourceFile {
                path,
                identity: identity(index, 0),
            }
        })
        .collect();
    let ids = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    (library, ids)
}

/// Indexes the photo at `index` again with the file's keywords, as a scan
/// that saw it change on disk (`generation`) would.
fn index_keywords(
    workspace: &Workspace,
    library: &mut Library,
    ids: &[PhotoId],
    index: usize,
    generation: i64,
    keywords: &[&str],
    hierarchical: &[&str],
) {
    let root = library.open_root(&workspace.photos()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let path = workspace.photos().join(format!("{index:03}.raf"));
    library
        .register(
            scan,
            &[SourceFile {
                path,
                identity: identity(index, generation),
            }],
        )
        .expect("register");
    let details = PhotoDetails {
        embedded: Descriptive {
            keywords: keywords.iter().map(|keyword| (*keyword).into()).collect(),
            hierarchical_keywords: hierarchical.iter().map(|path| (*path).into()).collect(),
            ..Descriptive::default()
        },
        ..PhotoDetails::default()
    };
    library
        .record_indexed(
            scan,
            &[IndexedPhoto {
                id: ids[index].clone(),
                identity: identity(index, generation),
                fingerprint: Some(format!("fp-{index}-{generation}")),
                outcome: IndexOutcome::Indexed {
                    extractor_version: 3,
                    metadata: Box::new(PhotoMetadata {
                        orientation: 1,
                        ..PhotoMetadata::default()
                    }),
                    details: Some(Box::new(details)),
                    thumbnail: None,
                },
            }],
        )
        .expect("index");
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
}

fn path(levels: &str) -> KeywordTarget {
    KeywordTarget::Path(catalog_sqlite::parse_keyword_path(levels).expect("path"))
}

fn find(tree: &KeywordTree, typed: &str) -> KeywordId {
    let levels = catalog_sqlite::parse_keyword_path(typed).expect("path");
    tree.find_path(&levels)
        .unwrap_or_else(|| panic!("{typed} in the tree"))
}

/// Each photo's keywords as shown paths, in the photo's keyword order.
fn shown(library: &Library, id: &PhotoId) -> Vec<String> {
    let tree = library.keyword_tree().expect("tree");
    let photo = library.photo(id).expect("query").expect("photo");
    photo
        .effective_descriptive()
        .map(|descriptive| descriptive.keywords.clone())
        .unwrap_or_default()
        .iter()
        .map(|name| {
            let ids = photo
                .keywords
                .assigned
                .iter()
                .copied()
                .filter(|id| tree.get(*id).is_some_and(|keyword| &keyword.name == name))
                .collect::<Vec<_>>();
            assert_eq!(ids.len(), 1, "{name}");
            tree.shown_path(ids[0])
        })
        .collect()
}

fn file_names(photos: Vec<catalog_sqlite::LibraryPhoto>) -> Vec<String> {
    photos.into_iter().map(|photo| photo.file_name).collect()
}

/// Library v9 moves every photo's effective keywords into the tree where
/// the file's hierarchy says, marks catalog-edited ones, strips keywords
/// from the descriptive edits and keeps every other edit.
#[test]
fn a_library_v8_catalog_moves_its_keywords_into_the_tree() {
    let workspace = Workspace::new("v9");
    let (mut library, ids) = catalog_with_photos(&workspace, 4);
    index_keywords(
        &workspace,
        &mut library,
        &ids,
        0,
        1,
        &["Copenhagen", "harbour"],
        &["Places|Denmark|Copenhagen"],
    );
    index_keywords(&workspace, &mut library, &ids, 1, 1, &["Copenhagen"], &[]);
    index_keywords(&workspace, &mut library, &ids, 2, 1, &["Ærø"], &[]);
    drop(library);

    let raw = Connection::open(workspace.catalog()).expect("raw");
    raw.execute_batch(DOWNGRADE_TO_V8).expect("downgrade");
    let mut edited = DescriptiveEdits::default();
    edited.set_text(EditField::Title, "Kept");
    edited.set_text(EditField::Keywords, "ærø, Boats");
    let mut only_keywords = DescriptiveEdits::default();
    only_keywords.set_text(EditField::Keywords, "Aarhus");
    for (id, edits) in [(&ids[2], edited), (&ids[3], only_keywords)] {
        raw.execute(
            "INSERT INTO photo_descriptive_edits (photo_id, edits_json, updated_unix_ms)
             VALUES (?1, ?2, 0)",
            params![id.as_str(), edits.encode()],
        )
        .expect("v8 edit");
    }
    drop(raw);

    let library = Library::open(&workspace.catalog()).expect("migrate");
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    let tree = library.keyword_tree().expect("tree");
    let shown_tree: Vec<String> = tree
        .in_order()
        .into_iter()
        .map(|id| tree.shown_path(id))
        .collect();
    assert_eq!(
        shown_tree,
        [
            "Aarhus",
            "Boats",
            "harbour",
            "Places",
            "Places › Denmark",
            "Places › Denmark › Copenhagen",
            "ærø",
        ]
    );
    assert_eq!(
        shown(&library, &ids[0]),
        ["Places › Denmark › Copenhagen", "harbour"]
    );
    assert_eq!(
        shown(&library, &ids[1]),
        ["Places › Denmark › Copenhagen"],
        "a bare name finds its one place"
    );
    assert_eq!(shown(&library, &ids[2]), ["Boats", "ærø"]);
    assert_eq!(shown(&library, &ids[3]), ["Aarhus"]);
    let origins: Vec<KeywordsOrigin> = library
        .photo_keywords(&ids)
        .expect("origins")
        .into_iter()
        .map(|(_, origin, _)| origin)
        .collect();
    assert_eq!(
        origins,
        [
            KeywordsOrigin::File,
            KeywordsOrigin::File,
            KeywordsOrigin::Catalog,
            KeywordsOrigin::Catalog,
        ]
    );
    let two = library.photo(&ids[2]).expect("query").expect("photo");
    let record = two.descriptive.as_deref().expect("record");
    assert_eq!(record.edits().title.as_deref(), Some("Kept"));
    assert_eq!(record.edits().keywords, None, "stripped from the edits");
    let raw = Connection::open(workspace.catalog()).expect("raw");
    let rows: i64 = raw
        .query_row("SELECT COUNT(*) FROM photo_descriptive_edits", [], |row| {
            row.get(0)
        })
        .expect("rows");
    assert_eq!(rows, 1, "an edit of keywords only is gone");
}

/// Names are unique among siblings by their Danish-aware key: case and
/// Unicode normalisation fold, æøå stay letters of their own.
#[test]
fn sibling_names_fold_case_and_keep_danish_letters() {
    let workspace = Workspace::new("names");
    let (mut library, _) = catalog_with_photos(&workspace, 0);
    let (island, _) = library
        .create_keyword(None, &["Places".into(), "Ærø".into()])
        .expect("create");
    let (same, change) = library
        .create_keyword(None, &["places".into(), "ærø".into()])
        .expect("existing");
    assert_eq!(same, island);
    assert!(change.is_empty());
    let (aero, _) = library
        .create_keyword(None, &["Places".into(), "Aero".into()])
        .expect("a different name");
    assert_ne!(aero, island);
    let decomposed = "Ae\u{0301}rø";
    let (accent, _) = library
        .create_keyword(None, &["Places".into(), "Aérø".into()])
        .expect("composed");
    let (again, _) = library
        .create_keyword(None, &["Places".into(), decomposed.into()])
        .expect("decomposed");
    assert_eq!(accent, again, "NFC folds the decomposed form");
    assert!(matches!(
        library.edit_keyword(
            aero,
            &KeywordEdit {
                name: Some("ÆRØ".into()),
                ..KeywordEdit::default()
            }
        ),
        Err(CatalogError::KeywordNameTaken(_))
    ));
    for bad in ["", "  ", "a>b", "a|b", "a,b", "a;b", "a›b"] {
        assert!(
            library.create_keyword(None, &[bad.into()]).is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn a_keyword_cannot_move_into_its_own_subtree() {
    let workspace = Workspace::new("move");
    let (mut library, ids) = catalog_with_photos(&workspace, 1);
    library
        .assign_keywords(&ids, &[path("Places > Denmark > Copenhagen")], &[])
        .expect("assign");
    let tree = library.keyword_tree().expect("tree");
    let places = find(&tree, "Places");
    let denmark = find(&tree, "Places > Denmark");
    let copenhagen = find(&tree, "Places > Denmark > Copenhagen");
    for target in [places, copenhagen] {
        assert!(matches!(
            library.edit_keyword(
                places,
                &KeywordEdit {
                    parent: Some(Some(target)),
                    ..KeywordEdit::default()
                }
            ),
            Err(CatalogError::InvalidKeyword(_))
        ));
    }
    let change = library
        .edit_keyword(
            denmark,
            &KeywordEdit {
                parent: Some(None),
                ..KeywordEdit::default()
            },
        )
        .expect("move to the top level");
    assert_eq!(shown(&library, &ids[0]), ["Denmark › Copenhagen"]);
    assert_eq!(
        library.photo_keywords(&ids).expect("origin")[0].1,
        KeywordsOrigin::Catalog,
        "assigned here"
    );
    library.undo_keywords(&change).expect("undo");
    assert_eq!(shown(&library, &ids[0]), ["Places › Denmark › Copenhagen"]);
    library.redo_keywords(&change).expect("redo");
    assert_eq!(shown(&library, &ids[0]), ["Denmark › Copenhagen"]);
}

/// Merging moves photos and children to the target, and the source's name
/// and synonyms become the target's synonyms.
#[test]
fn merging_carries_photos_children_and_synonyms() {
    let workspace = Workspace::new("merge");
    let (mut library, ids) = catalog_with_photos(&workspace, 3);
    library
        .assign_keywords(&ids[..1], &[path("Animals > Kitty > Tabby")], &[])
        .expect("kitty");
    library
        .assign_keywords(
            &ids[1..2],
            &[path("Animals > Cat > Tabby"), path("Animals > Kitty")],
            &[],
        )
        .expect("cat");
    library
        .assign_keywords(&ids[2..], &[path("Animals > Kitty")], &[])
        .expect("third");
    let tree = library.keyword_tree().expect("tree");
    let kitty = find(&tree, "Animals > Kitty");
    let cat = find(&tree, "Animals > Cat");
    library
        .edit_keyword(
            kitty,
            &KeywordEdit {
                synonyms: Some(vec!["Mis".into()]),
                ..KeywordEdit::default()
            },
        )
        .expect("synonyms");
    let before: Vec<Vec<String>> = ids.iter().map(|id| shown(&library, id)).collect();
    let change = library.merge_keyword(kitty, cat).expect("merge");
    let tree = library.keyword_tree().expect("tree");
    assert!(!tree.contains(kitty));
    assert_eq!(tree.get(cat).expect("cat").synonyms, ["Kitty", "Mis"]);
    assert_eq!(shown(&library, &ids[0]), ["Animals › Cat › Tabby"]);
    assert_eq!(
        shown(&library, &ids[1]),
        ["Animals › Cat", "Animals › Cat › Tabby"],
        "the same-name children merged"
    );
    assert_eq!(shown(&library, &ids[2]), ["Animals › Cat"]);
    let text = PhotoFilter {
        text: "mis".into(),
        ..PhotoFilter::default()
    };
    assert_eq!(
        file_names(library.all_photos(&text).expect("synonym search")).len(),
        2,
        "a synonym finds the photos with the keyword itself"
    );
    library.undo_keywords(&change).expect("undo");
    let after: Vec<Vec<String>> = ids.iter().map(|id| shown(&library, id)).collect();
    assert_eq!(after, before);
    let tree = library.keyword_tree().expect("tree");
    assert_eq!(tree.get(kitty).expect("kitty back").synonyms, ["Mis"]);
    assert!(tree.get(cat).expect("cat").synonyms.is_empty());
    library.redo_keywords(&change).expect("redo");
    assert!(!library.keyword_tree().expect("tree").contains(kitty));
    assert!(matches!(
        library.merge_keyword(cat, cat),
        Err(CatalogError::InvalidKeyword(_))
    ));
}

/// What an export writes (#228, step 3) for a Lightroom-style tree:
/// `Places › Denmark › Copenhagen` with Denmark excluded and København a
/// synonym of Copenhagen, a client keyword under an excluded level, a
/// keyword that does not export its parents or synonyms, and a private one.
#[test]
fn export_keywords_follow_the_flags_and_cut_paths_at_excluded_levels() {
    let workspace = Workspace::new("export");
    let (mut library, ids) = catalog_with_photos(&workspace, 2);
    library
        .assign_keywords(
            &ids[..1],
            &[path("Places > Denmark > Copenhagen"), path("places")],
            &[],
        )
        .expect("first");
    library
        .assign_keywords(
            &ids[1..],
            &[
                path("Places > Italy > Rome"),
                path("Clients > ACME > Brief"),
                path("People > Family > Anna"),
                path("to print"),
            ],
            &[],
        )
        .expect("second");
    let tree = library.keyword_tree().expect("tree");
    let edit = |library: &mut Library, typed: &str, edit: KeywordEdit| {
        library
            .edit_keyword(find(&tree, typed), &edit)
            .unwrap_or_else(|error| panic!("{typed}: {error}"));
    };
    let excluded = || KeywordEdit {
        export: Some(false),
        ..KeywordEdit::default()
    };
    edit(&mut library, "Places > Denmark", excluded());
    edit(&mut library, "Clients > ACME", excluded());
    edit(&mut library, "to print", excluded());
    edit(
        &mut library,
        "Places > Denmark > Copenhagen",
        KeywordEdit {
            synonyms: Some(vec!["København".into(), "COPENHAGEN".into()]),
            ..KeywordEdit::default()
        },
    );
    edit(
        &mut library,
        "Places > Italy > Rome",
        KeywordEdit {
            synonyms: Some(vec!["Roma".into()]),
            export_synonyms: Some(false),
            ..KeywordEdit::default()
        },
    );
    edit(
        &mut library,
        "People > Family > Anna",
        KeywordEdit {
            export_parents: Some(false),
            ..KeywordEdit::default()
        },
    );
    let tree = library.keyword_tree().expect("tree");
    let exported = |id: &PhotoId| {
        let photo = library.photo(id).expect("query").expect("photo");
        tree.export_keywords(&photo.keywords.assigned)
    };

    let copenhagen = exported(&ids[0]);
    assert_eq!(copenhagen.leaves, ["Copenhagen", "Places"]);
    assert_eq!(
        copenhagen.with_hierarchy,
        ["Copenhagen", "Places", "København"],
        "Denmark is excluded; Places and the synonym are written once"
    );
    assert_eq!(
        copenhagen.paths,
        ["Places"],
        "the path is cut at the excluded Denmark"
    );

    let second = exported(&ids[1]);
    assert_eq!(second.leaves, ["Anna", "Brief", "Rome"], "not to print");
    assert_eq!(
        second.with_hierarchy,
        ["Anna", "Brief", "Rome", "Clients", "Italy", "Places"],
        "no Family (Anna does not export parents), no ACME, no Roma"
    );
    assert_eq!(
        second.paths,
        ["People|Family|Anna", "Clients", "Places|Italy|Rome"]
    );

    // An excluded top level leaves no path, but the keyword stays flat.
    edit(&mut library, "Clients", excluded());
    let tree = library.keyword_tree().expect("tree");
    let photo = library.photo(&ids[1]).expect("query").expect("photo");
    let second = tree.export_keywords(&photo.keywords.assigned);
    assert_eq!(
        second.with_hierarchy,
        ["Anna", "Brief", "Rome", "Italy", "Places"]
    );
    assert_eq!(second.paths, ["People|Family|Anna", "Places|Italy|Rome"]);
    assert_eq!(tree.export_keywords(&[]), Default::default());
}

#[test]
fn deleting_takes_the_subtree_and_undo_puts_back_ids_and_photos() {
    let workspace = Workspace::new("delete");
    let (mut library, ids) = catalog_with_photos(&workspace, 2);
    library
        .assign_keywords(
            &ids,
            &[path("Places > Denmark > Copenhagen"), path("Boats")],
            &[],
        )
        .expect("assign");
    let tree = library.keyword_tree().expect("tree");
    let denmark = find(&tree, "Places > Denmark");
    let copenhagen = find(&tree, "Places > Denmark > Copenhagen");
    let uuid = tree.get(copenhagen).expect("copenhagen").uuid.clone();
    let change = library.delete_keyword(denmark).expect("delete");
    assert_eq!(change.deleted().len(), 2);
    assert_eq!(shown(&library, &ids[0]), ["Boats"]);
    library.undo_keywords(&change).expect("undo");
    let tree = library.keyword_tree().expect("tree");
    assert_eq!(tree.get(copenhagen).expect("same id").uuid, uuid);
    assert_eq!(
        shown(&library, &ids[1]),
        ["Boats", "Places › Denmark › Copenhagen"]
    );
    library.redo_keywords(&change).expect("redo");
    assert!(!library.keyword_tree().expect("tree").contains(copenhagen));
}

#[test]
fn purging_removes_only_keywords_without_photos_below_them() {
    let workspace = Workspace::new("purge");
    let (mut library, ids) = catalog_with_photos(&workspace, 1);
    library
        .assign_keywords(&ids, &[path("Places > Denmark > Copenhagen")], &[])
        .expect("assign");
    library
        .create_keyword(None, &["Places".into(), "Sweden".into(), "Malmö".into()])
        .expect("unused");
    library
        .create_keyword(None, &["Unused".into()])
        .expect("unused");
    let change = library.purge_unused_keywords().expect("purge");
    let tree = library.keyword_tree().expect("tree");
    let left: Vec<String> = tree
        .in_order()
        .into_iter()
        .map(|id| tree.shown_path(id))
        .collect();
    assert_eq!(
        left,
        [
            "Places",
            "Places › Denmark",
            "Places › Denmark › Copenhagen"
        ]
    );
    library.undo_keywords(&change).expect("undo");
    assert_eq!(library.keyword_tree().expect("tree").len(), 6);
    assert!(
        library
            .purge_unused_keywords()
            .expect("again")
            .deleted()
            .len()
            == 3
    );
    assert!(library.purge_unused_keywords().expect("nothing").is_empty());
}

/// Counts are per keyword and below it, each photo once; the filter takes
/// the subtree in SQL and agrees with `PhotoFilter::matches`.
#[test]
fn counts_and_filters_take_the_subtree_once_per_photo() {
    let workspace = Workspace::new("counts");
    let (mut library, ids) = catalog_with_photos(&workspace, 4);
    library
        .assign_keywords(
            &ids[..1],
            &[
                path("Places > Denmark > Copenhagen"),
                path("Places > Denmark"),
            ],
            &[],
        )
        .expect("both levels");
    library
        .assign_keywords(&ids[1..2], &[path("Places > Denmark > Aarhus")], &[])
        .expect("aarhus");
    library
        .assign_keywords(&ids[2..3], &[path("Places > Sweden")], &[])
        .expect("sweden");
    let tree = library.keyword_tree().expect("tree");
    let counts = library.keyword_counts(&tree).expect("counts");
    let count = |typed: &str| counts.get(&find(&tree, typed)).copied().unwrap_or(0);
    assert_eq!(count("Places"), 3);
    assert_eq!(count("Places > Denmark"), 2, "photo 0 counts once");
    assert_eq!(count("Places > Denmark > Copenhagen"), 1);
    assert_eq!(count("Places > Sweden"), 1);

    let all = library.all_photos(&PhotoFilter::default()).expect("all");
    for typed in ["Places", "Places > Denmark", "Places > Denmark > Aarhus"] {
        let filter = PhotoFilter {
            keywords: vec![find(&tree, typed)],
            ..PhotoFilter::default()
        };
        let sql = file_names(library.all_photos(&filter).expect("filter"));
        let matched: Vec<String> = all
            .iter()
            .filter(|photo| filter.matches(photo))
            .map(|photo| photo.file_name.clone())
            .collect();
        assert_eq!(sql, matched, "{typed}");
    }
    let denmark = find(&tree, "Places > Denmark");
    assert_eq!(
        file_names(
            library
                .keyword_photos(denmark, &PhotoFilter::default())
                .expect("source")
        ),
        ["000.raf", "001.raf"],
        "clicking Denmark shows Copenhagen's and Aarhus's photos"
    );
}

/// A photo's keywords follow its file until they are changed here; then
/// re-indexing leaves them alone.
#[test]
fn keywords_follow_the_file_until_changed_here() {
    let workspace = Workspace::new("ownership");
    let (mut library, ids) = catalog_with_photos(&workspace, 1);
    index_keywords(
        &workspace,
        &mut library,
        &ids,
        0,
        1,
        &["Copenhagen"],
        &["Places|Denmark|Copenhagen"],
    );
    assert_eq!(shown(&library, &ids[0]), ["Places › Denmark › Copenhagen"]);
    index_keywords(
        &workspace,
        &mut library,
        &ids,
        0,
        2,
        &["Copenhagen", "Harbour"],
        &["Places|Denmark|Copenhagen"],
    );
    assert_eq!(
        shown(&library, &ids[0]),
        ["Places › Denmark › Copenhagen", "Harbour"],
        "a file-owned photo re-adopts"
    );
    let tree = library.keyword_tree().expect("tree");
    let harbour = find(&tree, "Harbour");
    let (change, _) = library
        .assign_keywords(&ids, &[], &[harbour])
        .expect("remove here");
    assert_eq!(change.assignments(), (0, 1));
    index_keywords(
        &workspace,
        &mut library,
        &ids,
        0,
        3,
        &["Copenhagen", "Harbour", "Boats"],
        &["Places|Denmark|Copenhagen"],
    );
    assert_eq!(
        shown(&library, &ids[0]),
        ["Places › Denmark › Copenhagen"],
        "the catalog's keywords stay"
    );
    library.undo_keywords(&change).expect("undo");
    assert_eq!(
        library.photo_keywords(&ids).expect("origin")[0].1,
        KeywordsOrigin::File
    );
}

/// The keyword tree at the scale of a large catalog: 100,000 photos with
/// three of 2,000 leaf keywords each (2,220 keywords, 300,000 assignments).
/// A measurement, not a check; run it with
/// `cargo test --release -p catalog-sqlite --test keywords -- --ignored --nocapture at_scale`.
#[test]
#[ignore = "a measurement: builds a 100,000-photo catalog"]
fn the_keyword_tree_at_scale() {
    use std::time::Instant;

    const PHOTOS: usize = 100_000;
    const LEAVES: usize = 2_000;
    fn leaf(n: usize) -> (String, String) {
        let n = n % LEAVES;
        let name = format!("Leaf {n:04}");
        let path = format!(
            "Group {:02}|Sub {:02}-{}|{name}",
            n / 100,
            n / 100,
            n / 10 % 10
        );
        (name, path)
    }
    fn report(what: &str, started: Instant) {
        println!("{what}: {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    }

    let workspace = Workspace::new("scale");
    let mut library = Library::open(&workspace.catalog()).expect("open");
    let root = library.open_root(&workspace.photos()).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let files: Vec<SourceFile> = (0..PHOTOS)
        .map(|index| SourceFile {
            path: workspace.photos().join(format!("{index:06}.raf")),
            identity: identity(index, 0),
        })
        .collect();
    let ids: Vec<PhotoId> = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    let started = Instant::now();
    for chunk in (0..PHOTOS).collect::<Vec<_>>().chunks(1_000) {
        let indexed: Vec<IndexedPhoto> = chunk
            .iter()
            .map(|&index| {
                let leaves = [index * 7, index * 13 + 1, index * 31 + 2].map(leaf);
                IndexedPhoto {
                    id: ids[index].clone(),
                    identity: identity(index, 0),
                    fingerprint: Some(format!("fp-{index}")),
                    outcome: IndexOutcome::Indexed {
                        extractor_version: 3,
                        metadata: Box::new(PhotoMetadata {
                            orientation: 1,
                            ..PhotoMetadata::default()
                        }),
                        details: Some(Box::new(PhotoDetails {
                            embedded: Descriptive {
                                keywords: leaves.iter().map(|(name, _)| name.clone()).collect(),
                                hierarchical_keywords: leaves
                                    .iter()
                                    .map(|(_, path)| path.clone())
                                    .collect(),
                                ..Descriptive::default()
                            },
                            ..PhotoDetails::default()
                        })),
                        thumbnail: None,
                    },
                }
            })
            .collect();
        library.record_indexed(scan, &indexed).expect("index");
    }
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    report("index 100,000 photos with 3 keywords each", started);

    let started = Instant::now();
    let tree = library.keyword_tree().expect("tree");
    report(&format!("read the tree ({} keywords)", tree.len()), started);
    let started = Instant::now();
    let counts = library.keyword_counts(&tree).expect("counts");
    report("counts", started);
    for typed in [
        "Group 00",
        "Group 00 > Sub 00-0",
        "Group 00 > Sub 00-0 > Leaf 0000",
    ] {
        let id = find(&tree, typed);
        let started = Instant::now();
        let photos = library
            .keyword_photos(id, &PhotoFilter::default())
            .expect("photos");
        report(
            &format!("{typed} as the source ({} photos)", photos.len()),
            started,
        );
        assert_eq!(photos.len() as u64, counts[&id]);
    }
    let group = find(&tree, "Group 00");
    let started = Instant::now();
    let filtered = library
        .all_photos(&PhotoFilter {
            keywords: vec![group],
            ..PhotoFilter::default()
        })
        .expect("filtered");
    report(
        &format!("All Photos filtered on Group 00 ({})", filtered.len()),
        started,
    );
    let started = Instant::now();
    let all = library.all_photos(&PhotoFilter::default()).expect("all");
    report(&format!("All Photos ({})", all.len()), started);

    let started = Instant::now();
    let mut checks: std::collections::HashMap<KeywordId, usize> = Default::default();
    for photo in &all[..1_000] {
        for keyword in &photo.keywords.scope {
            *checks.entry(*keyword).or_default() += 1;
        }
    }
    report(
        &format!("checkboxes for 1,000 selected ({} keywords)", checks.len()),
        started,
    );

    let started = Instant::now();
    let (assigned, _) = library
        .assign_keywords(&ids[..5_000], &[path("Places > Denmark > Copenhagen")], &[])
        .expect("assign");
    report("assign a new path to 5,000 photos", started);
    let started = Instant::now();
    let (b, _) = library
        .assign_keywords(&ids[..5_000], &[path("Places > Denmark > Aarhus")], &[])
        .expect("assign");
    report("assign another to them (already the catalog's)", started);
    library.undo_keywords(&b).expect("undo");
    let started = Instant::now();
    library.undo_keywords(&assigned).expect("undo assign");
    report("undo it", started);

    let started = Instant::now();
    library
        .edit_keyword(
            group,
            &KeywordEdit {
                name: Some("Gruppe 00".into()),
                ..KeywordEdit::default()
            },
        )
        .expect("rename");
    report("rename a keyword", started);
    let started = Instant::now();
    let deleted = library.delete_keyword(group).expect("delete");
    report(
        &format!(
            "delete Group 00 and the 110 keywords below it ({} photos)",
            counts[&group]
        ),
        started,
    );
    let started = Instant::now();
    library.undo_keywords(&deleted).expect("undo delete");
    report("undo it", started);
    drop(library);

    let raw = Connection::open(workspace.catalog()).expect("raw");
    raw.execute_batch(DOWNGRADE_TO_V8).expect("downgrade");
    drop(raw);
    let started = Instant::now();
    let library = Library::open(&workspace.catalog()).expect("migrate");
    report(
        "migrate the catalog from v8 to v9 (with the backup)",
        started,
    );

    let tree = library.keyword_tree().expect("tree");
    assert_eq!(tree.len(), 2_220);

    // Where showing photos spends its time: the subtree in SQL, then the
    // rows themselves, with and without keywords and descriptive metadata.
    let raw = Connection::open(workspace.catalog()).expect("raw");
    let group = find(&tree, "Group 00");
    let started = Instant::now();
    let photos: i64 = raw
        .query_row(
            "SELECT count(*) FROM photos p WHERE p.id IN (SELECT photo_id FROM photo_keywords
             WHERE keyword_id IN (WITH RECURSIVE subtree(id) AS (SELECT ?1 UNION ALL
             SELECT k.id FROM keywords k JOIN subtree s ON k.parent_id = s.id)
             SELECT id FROM subtree))",
            [group.value()],
            |row| row.get(0),
        )
        .expect("subtree");
    report(
        &format!("Group 00's photos in SQL alone ({photos})"),
        started,
    );
    let started = Instant::now();
    let all = library.all_photos(&PhotoFilter::default()).expect("all");
    report(
        &format!("All Photos after migrating ({})", all.len()),
        started,
    );
    raw.execute_batch("DELETE FROM photo_keywords")
        .expect("clear");
    let started = Instant::now();
    library.all_photos(&PhotoFilter::default()).expect("all");
    report("All Photos with no keywords", started);
    raw.execute_batch("UPDATE photo_metadata SET descriptive_json = NULL")
        .expect("clear");
    let started = Instant::now();
    library.all_photos(&PhotoFilter::default()).expect("all");
    report("All Photos with no descriptive metadata either", started);
}

#[test]
fn edits_mark_their_sidecars_waiting_in_the_same_transaction_only_when_saving_is_on() {
    let workspace = Workspace::new("sidecar-pending");
    let (mut library, ids) = catalog_with_photos(&workspace, 3);
    let titled = DescriptiveEdits {
        title: Some("Harbour".into()),
        ..DescriptiveEdits::default()
    };
    // Off (the default): edits mark nothing.
    library
        .set_descriptive_edits(&[(ids[0].clone(), titled.clone())])
        .expect("edit");
    library
        .assign_keywords(&ids[1..2], &[path("Places > Harbour")], &[])
        .expect("assign");
    assert!(library.pending_sidecars().expect("pending").is_empty());

    library
        .set_sidecar_settings(catalog_sqlite::SidecarSettings {
            auto_write: true,
            ..catalog_sqlite::SidecarSettings::default()
        })
        .expect("settings");
    library
        .set_descriptive_edits(&[(ids[0].clone(), DescriptiveEdits::default())])
        .expect("edit");
    let harbour = find(&library.keyword_tree().expect("tree"), "Places > Harbour");
    let change = library
        .edit_keyword(
            harbour,
            &KeywordEdit {
                name: Some("Quay".into()),
                ..KeywordEdit::default()
            },
        )
        .expect("rename");
    library.undo_keywords(&change).expect("undo");
    // The marks were committed with the edits: dropping the library before
    // any save is queued, as a crash would, keeps them.
    drop(library);
    let library = Library::open(&workspace.catalog()).expect("reopen");
    let mut waiting: Vec<_> = library
        .pending_sidecars()
        .expect("pending")
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    waiting.sort();
    let mut expected = vec![ids[0].clone(), ids[1].clone()];
    expected.sort();
    assert_eq!(waiting, expected);
}
