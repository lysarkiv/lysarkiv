//! With automatic sidecar saving on, a Lightroom import, a backfill and
//! their undo mark the photos they change as waiting for a sidecar save in
//! the same transaction, so quitting or a crash before the save is queued
//! cannot lose it.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    BackfillCatalog, BackfillPhoto, FileIdentity, ImportDecision, ImportState, KeywordRef, Library,
    LightroomImage, LightroomImport, LightroomPhoto, LightroomTree, LinkedPath, PhotoId,
    SidecarSettings, SourceFile, TreeKeyword,
};
use photo_metadata::DescriptiveEdits;

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-lightroom-sidecars-{name}-{}-{}",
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

    fn photo(&self, name: &str) -> PathBuf {
        self.0.join("photos").join(name)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn registered(library: &mut Library, workspace: &Workspace, name: &str) -> PhotoId {
    let path = workspace.photo(name);
    fs::write(&path, b"raw").expect("source");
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

fn image(id: i64, path: &Path) -> LightroomImage {
    LightroomImage {
        image_id: id,
        image_uuid: format!("UUID-{id}"),
        lightroom_path: path.display().to_string(),
        keywords: vec![LinkedPath::new(vec!["Places".to_owned()], Some(5))],
        collections: Vec::new(),
        legacy: false,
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

fn places() -> LightroomTree {
    LightroomTree {
        keywords: vec![TreeKeyword {
            parent: None,
            name: "Places".to_owned(),
            item: "41".to_owned(),
            synonyms: Vec::new(),
            flags: None,
        }],
        collections: Vec::new(),
    }
}

fn saving_on(workspace: &Workspace) -> Library {
    let mut library = Library::open(&workspace.catalog()).expect("open");
    library
        .set_sidecar_settings(SidecarSettings {
            auto_write: true,
            ..SidecarSettings::default()
        })
        .expect("settings");
    library
}

/// Closes the catalog, as quitting or a crash would before any save is
/// queued, and reads the waiting photos after opening it again.
fn waiting_after_reopen(library: Library, workspace: &Workspace) -> (Library, Vec<PhotoId>) {
    drop(library);
    let mut library = Library::open(&workspace.catalog()).expect("reopen");
    let mut waiting: Vec<PhotoId> = library
        .pending_sidecars()
        .expect("pending")
        .into_iter()
        .map(|(id, generation)| {
            library
                .settle_sidecar_pending(&id, generation)
                .expect("settle");
            id
        })
        .collect();
    waiting.sort();
    (library, waiting)
}

#[test]
fn an_import_and_its_undo_and_redo_mark_their_photos_waiting() {
    let workspace = Workspace::new("import");
    let mut library = saving_on(&workspace);
    let titled = registered(&mut library, &workspace, "a.raf");
    let tagged = registered(&mut library, &workspace, "b.raf");
    let untouched = registered(&mut library, &workspace, "c.raf");
    let photos: Vec<LightroomPhoto> = ["a.raf", "b.raf", "c.raf"]
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let path = workspace.photo(name);
            LightroomPhoto {
                image: image(index as i64 + 1, &path),
                path,
                collections: Vec::new(),
                copies: Vec::new(),
            }
        })
        .collect();
    let outcome = library
        .import_lightroom(&import(&workspace), &places(), &photos, |index, current| {
            let mut edits = current.edits.clone();
            if index == 0 {
                edits = DescriptiveEdits {
                    title: Some("Harbour".into()),
                    ..edits
                };
            }
            ImportDecision {
                state: ImportState {
                    culling: current.culling,
                    edits,
                },
                keywords: (index == 1).then(|| vec![KeywordRef::Tree(0)]),
                develop: None,
            }
        })
        .expect("import");
    let (mut library, waiting) = waiting_after_reopen(library, &workspace);
    let mut expected = vec![titled.clone(), tagged.clone()];
    expected.sort();
    assert_eq!(waiting, expected);
    assert!(!waiting.contains(&untouched));

    let before: Vec<_> = outcome
        .changes
        .iter()
        .map(|change| (change.id.clone(), change.before.clone()))
        .collect();
    library
        .restore_lightroom_import(outcome.import, true, &before, &outcome.tree, &[])
        .expect("undo");
    let (mut library, waiting) = waiting_after_reopen(library, &workspace);
    assert_eq!(waiting, expected, "undo");

    let after: Vec<_> = outcome
        .changes
        .iter()
        .map(|change| (change.id.clone(), change.after.clone()))
        .collect();
    library
        .restore_lightroom_import(outcome.import, false, &after, &outcome.tree, &[])
        .expect("redo");
    let (_, waiting) = waiting_after_reopen(library, &workspace);
    assert_eq!(waiting, expected, "redo");
}

#[test]
fn a_backfill_and_its_undo_mark_their_photos_waiting_and_a_dry_run_does_not() {
    let workspace = Workspace::new("backfill");
    let mut library = saving_on(&workspace);
    let photo = registered(&mut library, &workspace, "a.raf");
    let path = workspace.photo("a.raf");
    let catalogs = [BackfillCatalog {
        catalog_path: workspace.0.join("Old.lrcat"),
        tree: places(),
        photos: vec![BackfillPhoto {
            photo: photo.clone(),
            collections: Vec::new(),
            keywords_stored: image(1, &path).keywords,
            collections_stored: Vec::new(),
        }],
    }];
    library
        .backfill_lightroom(&catalogs, false, |_, _, _| Some(vec![KeywordRef::Tree(0)]))
        .expect("dry run");
    let (mut library, waiting) = waiting_after_reopen(library, &workspace);
    assert!(waiting.is_empty(), "a dry run marks nothing");

    let change = library
        .backfill_lightroom(&catalogs, true, |_, _, _| Some(vec![KeywordRef::Tree(0)]))
        .expect("backfill");
    let (mut library, waiting) = waiting_after_reopen(library, &workspace);
    assert_eq!(waiting, vec![photo.clone()]);

    library
        .restore_lightroom_backfill(&change, true)
        .expect("undo");
    let (_, waiting) = waiting_after_reopen(library, &workspace);
    assert_eq!(waiting, vec![photo]);
}

#[test]
fn cancelling_at_commit_rolls_back_links_edits_and_pending_sidecars() {
    let workspace = Workspace::new("cancel-at-commit");
    let mut library = saving_on(&workspace);
    let photo = registered(&mut library, &workspace, "a.raf");
    let path = workspace.photo("a.raf");
    let before = fs::read(workspace.catalog()).unwrap();
    let photos = [LightroomPhoto {
        image: image(1, &path),
        path,
        collections: Vec::new(),
        copies: Vec::new(),
    }];
    let mut completed = 0;
    let result = library.import_lightroom_observed(
        &import(&workspace),
        &places(),
        &photos,
        |_, current| ImportDecision {
            state: ImportState {
                culling: current.culling,
                edits: DescriptiveEdits {
                    title: Some("Cancelled".into()),
                    ..current.edits.clone()
                },
            },
            keywords: Some(vec![KeywordRef::Tree(0)]),
            develop: None,
        },
        |done| {
            if done == photos.len() {
                completed += 1;
                if completed == 3 {
                    return Err(catalog_sqlite::CatalogError::Io(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "cancel before commit",
                    )));
                }
            }
            Ok(())
        },
    );
    assert!(
        matches!(result, Err(catalog_sqlite::CatalogError::Io(ref io)) if io.kind() == std::io::ErrorKind::Interrupted)
    );
    assert_eq!(completed, 3);
    assert_eq!(fs::read(workspace.catalog()).unwrap(), before);
    assert!(library.lightroom_links(&photo).unwrap().is_empty());
    assert!(library.lightroom_imports().unwrap().is_empty());
    assert_eq!(library.pending_sidecar_count().unwrap(), 0);
}
