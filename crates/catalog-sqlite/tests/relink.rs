//! Missing photos, relinking, detected moves and Remove from Catalog
//! (#227, step 4).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    Availability, CollectionKind, EditCatalog, FileIdentity, Flag, IndexOutcome, IndexedPhoto,
    KeywordId, KeywordTarget, LIBRARY_COMPONENT_VERSION, Library, PhotoDetails, PhotoFilter,
    PhotoId, PhotoMetadata, RelinkTarget, ScanOutcome, SourceFile,
};
use develop_settings::{ControlId, DevelopSettings, EditDocument, EditHistory, control};
use photo_metadata::Descriptive;
use rusqlite::Connection;

mod common;
use common::DOWNGRADE_TO_V10;

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "catalog-relink-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical workspace"))
    }

    fn dir(&self, relative: &str) -> PathBuf {
        let path = self.0.join(relative);
        fs::create_dir_all(&path).expect("folder");
        path
    }

    fn catalog(&self) -> PathBuf {
        self.0.join("catalog.sqlite3")
    }

    fn library(&self) -> Library {
        Library::open(&self.catalog()).expect("catalog")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A file as a scan lists it: `size` stands for its content, so the same
/// size gives the same fingerprint.
#[derive(Clone)]
struct Fake {
    path: PathBuf,
    size: u64,
    capture: &'static str,
}

fn fake(folder: &Path, name: &str, size: u64) -> Fake {
    Fake {
        path: folder.join(name),
        size,
        capture: "2024-05-01T10:00:00",
    }
}

fn identity(size: u64, modified_ns: i64) -> FileIdentity {
    FileIdentity {
        byte_size: size,
        modified_ns,
        change_token: format!("ctime-{modified_ns}"),
    }
}

/// One completed scan of `root` that finds `files` (registered and
/// indexed with a fingerprint and capture time). Returns their ids.
fn scan(library: &mut Library, root: &Path, files: &[Fake], modified_ns: i64) -> Vec<PhotoId> {
    scan_with(library, root, files, modified_ns, None, None)
}

/// [`scan`] with the files' details, and the import choice for adopting
/// their ratings and labels (`None` for a plain folder scan).
fn scan_with(
    library: &mut Library,
    root: &Path,
    files: &[Fake],
    modified_ns: i64,
    details: Option<PhotoDetails>,
    adopt_file_culling: Option<bool>,
) -> Vec<PhotoId> {
    let root = library.open_root(root).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let sources: Vec<SourceFile> = files
        .iter()
        .map(|file| SourceFile {
            path: file.path.clone(),
            identity: identity(file.size, modified_ns),
        })
        .collect();
    let registered = library.register(scan, &sources).expect("register");
    let ids: Vec<PhotoId> = registered
        .iter()
        .map(|registered| registered.photo.id.clone())
        .collect();
    if let Some(adopt) = adopt_file_culling {
        for id in &ids {
            library
                .set_import_file_culling(id, adopt)
                .expect("import choice");
        }
    }
    let results: Vec<IndexedPhoto> = registered
        .iter()
        .zip(files)
        .filter(|(registered, _)| registered.needs_index)
        .map(|(registered, file)| IndexedPhoto {
            id: registered.photo.id.clone(),
            identity: identity(file.size, modified_ns),
            fingerprint: Some(format!("sha256-headtail-v1:{}", file.size)),
            outcome: IndexOutcome::Indexed {
                extractor_version: 3,
                metadata: Box::new(PhotoMetadata {
                    capture_time: Some(file.capture.to_owned()),
                    orientation: 1,
                    ..PhotoMetadata::default()
                }),
                details: details.clone().map(Box::new),
                thumbnail: None,
            },
        })
        .collect();
    library.record_indexed(scan, &results).expect("record");
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    ids
}

/// A scan of `root` after it was moved to the Trash.
fn scan_gone(library: &mut Library, root: &Path) {
    let root = library
        .catalogued_folders()
        .expect("roots")
        .into_iter()
        .find(|folder| folder.root.path == root)
        .expect("catalogued")
        .root;
    let scan = library.begin_scan(root.id).expect("scan");
    library
        .finish_scan(scan, ScanOutcome::FolderMissing)
        .expect("finish");
}

/// Gives `photo` the catalog keyword "Places > Rome".
fn keyword(library: &mut Library, photo: &PhotoId) -> KeywordId {
    let (_, ids) = library
        .assign_keywords(
            std::slice::from_ref(photo),
            &[KeywordTarget::Path(vec!["Places".into(), "Rome".into()])],
            &[],
        )
        .expect("keyword");
    ids[0]
}

fn photo(library: &Library, id: &PhotoId) -> catalog_sqlite::LibraryPhoto {
    library.photo(id).expect("query").expect("photo")
}

fn develop(workspace: &Workspace, id: &PhotoId) {
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let spec = control(ControlId::EXPOSURE.as_str()).expect("exposure");
    let mut document = EditDocument::new(DevelopSettings::default(), EditHistory::new(50));
    document.preview(spec, 0.5).expect("preview");
    assert!(document.commit_control(spec));
    edits.save(id, &document).expect("save");
}

fn has_settings(workspace: &Workspace, id: &PhotoId) -> bool {
    EditCatalog::open(&workspace.catalog())
        .expect("edits")
        .committed_settings(std::slice::from_ref(id))
        .expect("settings")
        .contains_key(id)
}

/// A typical workflow: Trip (with Day 2) is culled, developed and collected
/// locally, rsynced to a catalogued NAS folder, and trashed.
struct Trip {
    workspace: Workspace,
    local: PathBuf,
    nas: PathBuf,
    old: Vec<PhotoId>,
    new: Vec<PhotoId>,
    collection: catalog_sqlite::CollectionId,
}

fn trip(nas_first: bool) -> (Trip, Library) {
    let workspace = Workspace::new("trip");
    let local = workspace.dir("local/Trip");
    let nas = workspace.dir("nas/Trip");
    let mut library = workspace.library();
    let local_files = [
        fake(&local, "a.raf", 101),
        fake(&local, "b.raf", 102),
        fake(&local.join("Day 2"), "c.raf", 103),
    ];
    let old = scan(&mut library, &local, &local_files, 1);
    library.set_flag(&old[..1], Flag::Picked).expect("pick");
    library.set_rating(&old[1..2], 4).expect("rate");
    let collection = library
        .create_collection(CollectionKind::Collection, "Best", None)
        .expect("collection")
        .id;
    library
        .add_to_collection(collection, &old[..2])
        .expect("collect");
    develop(&workspace, &old[0]);
    let nas_files: Vec<Fake> = local_files
        .iter()
        .map(|file| Fake {
            path: nas.join(file.path.strip_prefix(&local).expect("inside")),
            ..file.clone()
        })
        .collect();
    let new = if nas_first {
        let new = scan(&mut library, &nas, &nas_files, 2);
        scan_gone(&mut library, &local);
        new
    } else {
        scan_gone(&mut library, &local);
        scan(&mut library, &nas, &nas_files, 2)
    };
    (
        Trip {
            workspace,
            local,
            nas,
            old,
            new,
            collection,
        },
        library,
    )
}

fn targets(trip: &Trip) -> Vec<RelinkTarget> {
    trip.old
        .iter()
        .zip(&trip.new)
        .enumerate()
        .map(|(index, (old, new))| RelinkTarget {
            id: old.clone(),
            path: photo_path(trip, index),
            identity: identity(101 + index as u64, 2),
            fingerprint: Some(format!("sha256-headtail-v1:{}", 101 + index)),
            merge: Some(new.clone()),
        })
        .collect()
}

fn photo_path(trip: &Trip, index: usize) -> PathBuf {
    match index {
        0 => trip.nas.join("a.raf"),
        1 => trip.nas.join("b.raf"),
        _ => trip.nas.join("Day 2/c.raf"),
    }
}

#[test]
fn library_v11_adds_move_candidates() {
    let workspace = Workspace::new("version");
    let library = workspace.library();
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    assert!(library.move_proposals().expect("proposals").is_empty());
}

#[test]
fn a_library_v10_catalog_gains_move_candidates_and_keeps_its_work() {
    let (trip, library) = trip(true);
    drop(library);
    let raw = Connection::open(trip.workspace.catalog()).expect("raw");
    raw.execute_batch(DOWNGRADE_TO_V10).expect("downgrade");
    let tables: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('move_candidates', 'photos_move')",
            [],
            |row| row.get(0),
        )
        .expect("tables");
    assert_eq!(tables, 0);
    drop(raw);

    let mut library = trip.workspace.library();
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    // A v10 catalog had no detected moves; its missing photos and their
    // work are all still there, and they relink as before.
    assert!(library.move_proposals().expect("proposals").is_empty());
    assert_eq!(library.missing_count().expect("count"), 3);
    let record = library.relink(&targets(&trip), &trip.nas).expect("relink");
    assert_eq!(record.relinked.len(), 3);
    assert_eq!(library.missing_count().expect("count"), 0);
    assert_eq!(photo(&library, &trip.old[0]).culling.flag, Flag::Picked);
    assert_eq!(photo(&library, &trip.old[1]).culling.rating, 4);
    assert!(has_settings(&trip.workspace, &trip.old[0]));
    assert_eq!(
        library
            .collection_photos(trip.collection, &PhotoFilter::default())
            .expect("members")
            .len(),
        2
    );
}

#[test]
fn a_move_is_detected_in_either_order_and_grouped_by_folder() {
    for nas_first in [true, false] {
        let (trip, library) = trip(nas_first);
        assert_eq!(library.missing_count().expect("count"), 3, "{nas_first}");
        let proposals = library.move_proposals().expect("proposals");
        assert_eq!(proposals.len(), 1, "one proposal for Trip ({nas_first})");
        let proposal = &proposals[0];
        assert_eq!(proposal.from, trip.local);
        assert_eq!(proposal.to, trip.nas);
        assert_eq!(proposal.photos.len(), 3);
        for id in &trip.old {
            assert!(proposal.photos.contains(id));
        }
    }
}

#[test]
fn a_twin_that_sat_beside_the_photos_is_offered_but_not_proposed() {
    for nas_first in [true, false] {
        let workspace = Workspace::new("stray");
        let local = workspace.dir("local/Trip");
        let nas = workspace.dir("nas/Trip");
        let selects = workspace.dir("desk/Selects");
        let mut library = workspace.library();
        let files = [
            fake(&local, "a.raf", 101),
            fake(&local, "b.raf", 102),
            fake(&local.join("Day 2"), "c.raf", 103),
        ];
        let old = scan(&mut library, &local, &files, 1);
        // A copy of a.raf kept elsewhere all along, with no work of its own.
        scan(&mut library, &selects, &[fake(&selects, "a.raf", 101)], 1);
        let copies: Vec<Fake> = files
            .iter()
            .map(|file| Fake {
                path: nas.join(file.path.strip_prefix(&local).expect("inside")),
                ..file.clone()
            })
            .collect();
        if nas_first {
            scan(&mut library, &nas, &copies, 2);
            scan_gone(&mut library, &local);
        } else {
            scan_gone(&mut library, &local);
            scan(&mut library, &nas, &copies, 2);
        }
        let proposals = library.move_proposals().expect("proposals");
        assert_eq!(proposals.len(), 1, "one move, not split ({nas_first})");
        let proposal = &proposals[0];
        assert_eq!(proposal.from, local);
        assert_eq!(
            proposal.to, nas,
            "the folder holding them all ({nas_first})"
        );
        assert_eq!(proposal.photos.len(), 3);
        assert_eq!(proposal.alternatives.len(), 1, "{nas_first}");
        assert_eq!(proposal.alternatives[0].to, selects);
        assert_eq!(proposal.alternatives[0].photos, vec![old[0].clone()]);
    }
}

#[test]
fn between_single_twins_the_folder_keeping_the_name_is_proposed() {
    let workspace = Workspace::new("names");
    let local = workspace.dir("local/Rome");
    let nas = workspace.dir("nas/Rome");
    let selects = workspace.dir("desk/Selects");
    let mut library = workspace.library();
    let old = scan(&mut library, &local, &[fake(&local, "a.raf", 101)], 1);
    scan(&mut library, &selects, &[fake(&selects, "a.raf", 101)], 1);
    scan(&mut library, &nas, &[fake(&nas, "a.raf", 101)], 2);
    scan_gone(&mut library, &local);
    let proposals = library.move_proposals().expect("proposals");
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].to, nas);
    assert_eq!(proposals[0].photos, old);
    assert_eq!(proposals[0].alternatives.len(), 1);
    assert_eq!(proposals[0].alternatives[0].to, selects);
}

#[test]
fn copies_that_are_both_present_are_not_a_move() {
    let workspace = Workspace::new("duplicates");
    let local = workspace.dir("local/Trip");
    let nas = workspace.dir("nas/Trip");
    let mut library = workspace.library();
    scan(&mut library, &local, &[fake(&local, "a.raf", 101)], 1);
    scan(&mut library, &nas, &[fake(&nas, "a.raf", 101)], 2);
    assert!(library.move_proposals().expect("proposals").is_empty());
}

#[test]
fn a_different_file_or_capture_time_or_a_twin_with_work_is_not_a_move() {
    let workspace = Workspace::new("differs");
    let local = workspace.dir("local/Trip");
    let nas = workspace.dir("nas/Trip");
    let mut library = workspace.library();
    let old = scan(
        &mut library,
        &local,
        &[fake(&local, "a.raf", 101), fake(&local, "b.raf", 102)],
        1,
    );
    assert_eq!(old.len(), 2);
    scan_gone(&mut library, &local);
    let mut later = fake(&nas, "b.raf", 102);
    later.capture = "2024-05-02T10:00:00";
    // a.raf has another size; b.raf another capture time.
    scan(&mut library, &nas, &[fake(&nas, "a.raf", 999), later], 2);
    assert!(library.move_proposals().expect("proposals").is_empty());

    // A twin culled at the new place is not merged away.
    let other = workspace.dir("other/Trip");
    let twin = scan(&mut library, &other, &[fake(&other, "c.raf", 103)], 3);
    library.set_rating(&twin, 2).expect("rate");
    let gone = workspace.dir("gone/Trip");
    scan(&mut library, &gone, &[fake(&gone, "c.raf", 103)], 4);
    scan_gone(&mut library, &gone);
    assert!(library.move_proposals().expect("proposals").is_empty());
}

fn rated_and_labelled() -> PhotoDetails {
    PhotoDetails {
        embedded: Descriptive {
            rating: Some(4),
            label: Some("Red".into()),
            ..Default::default()
        },
        ..PhotoDetails::default()
    }
}

#[test]
fn a_moved_photo_with_file_ratings_is_still_proposed_and_keeps_its_work() {
    for adopt in [Some(true), Some(false), None] {
        let workspace = Workspace::new("rated-move");
        let local = workspace.dir("local/Trip");
        let nas = workspace.dir("nas/Trip");
        let mut library = workspace.library();
        let old = scan(&mut library, &local, &[fake(&local, "a.raf", 101)], 1);
        library.set_flag(&old, Flag::Picked).expect("pick");
        develop(&workspace, &old[0]);
        scan_gone(&mut library, &local);
        let new = scan_with(
            &mut library,
            &nas,
            &[fake(&nas, "a.raf", 101)],
            2,
            Some(rated_and_labelled()),
            adopt,
        );
        let found = photo(&library, &new[0]);
        assert_eq!(
            found.culling.rating,
            if adopt == Some(true) { 4 } else { 0 }
        );
        assert!(
            !found.culling.reviewed,
            "file marks are not work ({adopt:?})"
        );

        let proposals = library.move_proposals().expect("proposals");
        assert_eq!(proposals.len(), 1, "the move is still proposed ({adopt:?})");
        assert_eq!(proposals[0].photos, old);
        let targets = vec![RelinkTarget {
            id: old[0].clone(),
            path: nas.join("a.raf"),
            identity: identity(101, 2),
            fingerprint: Some("sha256-headtail-v1:101".to_owned()),
            merge: Some(new[0].clone()),
        }];
        let record = library.relink(&targets, &nas).expect("relink");
        assert_eq!(record.relinked, old);
        assert_eq!(record.merged, new);
        let kept = photo(&library, &old[0]);
        assert_eq!(kept.path, nas.join("a.raf"));
        assert_eq!(kept.culling.flag, Flag::Picked);
        assert!(has_settings(&workspace, &old[0]));
    }
}

#[test]
fn a_plain_folder_scan_does_not_adopt_file_ratings_or_labels() {
    let workspace = Workspace::new("plain-scan");
    let folder = workspace.dir("Shoot");
    let mut library = workspace.library();
    let ids = scan_with(
        &mut library,
        &folder,
        &[fake(&folder, "a.raf", 101)],
        1,
        Some(rated_and_labelled()),
        None,
    );
    let photo = photo(&library, &ids[0]);
    assert_eq!(photo.culling.rating, 0);
    assert_eq!(photo.culling.color_label, catalog_sqlite::ColorLabel::None);
    assert!(!photo.culling.reviewed);
}

#[test]
fn a_dismissed_proposal_is_not_proposed_again() {
    let (trip, mut library) = trip(false);
    let proposal = library.move_proposals().expect("proposals").remove(0);
    assert_eq!(library.dismiss_moves(&proposal.photos).expect("dismiss"), 3);
    assert!(library.move_proposals().expect("proposals").is_empty());
    drop(library);
    // Nor after a restart and another scan of the NAS.
    let mut library = trip.workspace.library();
    let nas_files = [fake(&trip.nas, "a.raf", 101)];
    scan(&mut library, &trip.nas, &nas_files, 2);
    assert!(library.move_proposals().expect("proposals").is_empty());
}

#[test]
fn a_relink_keeps_ids_and_work_merges_duplicates_and_undoes() {
    let (trip, mut library) = trip(false);
    let rome = keyword(&mut library, &trip.old[2]);
    let record = library.relink(&targets(&trip), &trip.nas).expect("relink");
    assert_eq!(record.relinked, trip.old);
    assert_eq!(record.merged, trip.new);
    assert_eq!(record.skipped, 0);
    // The NAS folder was catalogued already.
    assert_eq!(record.catalogued, None);
    for (index, id) in trip.old.iter().enumerate() {
        let photo = photo(&library, id);
        assert_eq!(photo.path, photo_path(&trip, index));
        assert_eq!(photo.availability, Availability::Online);
        assert_eq!(
            photo.identity.as_ref().map(|identity| identity.modified_ns),
            Some(2)
        );
        assert!(library.photo(&trip.new[index]).expect("query").is_none());
    }
    assert_eq!(photo(&library, &trip.old[0]).culling.flag, Flag::Picked);
    assert_eq!(photo(&library, &trip.old[1]).culling.rating, 4);
    assert!(has_settings(&trip.workspace, &trip.old[0]));
    assert_eq!(
        library
            .collection_photos(trip.collection, &PhotoFilter::default())
            .expect("members")
            .len(),
        2
    );
    assert_eq!(photo(&library, &trip.old[2]).keywords.assigned, vec![rome]);
    assert_eq!(library.missing_count().expect("count"), 0);
    assert!(library.move_proposals().expect("proposals").is_empty());
    assert_eq!(library.photo_count().expect("count"), 3);
    // The trashed catalogued folder is gone from the catalog.
    let roots: Vec<PathBuf> = library
        .catalogued_folders()
        .expect("roots")
        .into_iter()
        .map(|folder| folder.root.path)
        .collect();
    assert_eq!(roots, vec![trip.nas.clone()]);

    assert_eq!(library.undo_relink(&record).expect("undo"), 3);
    for (index, id) in trip.old.iter().enumerate() {
        let photo = photo(&library, id);
        assert!(
            photo.path.starts_with(&trip.local),
            "{}",
            photo.path.display()
        );
        assert_eq!(photo.availability, Availability::Missing);
        let new = library
            .photo(&trip.new[index])
            .expect("query")
            .expect("back");
        assert_eq!(new.path, photo_path(&trip, index));
        assert!(new.fingerprint.is_some());
        assert!(new.metadata.is_some(), "its metadata came back");
    }
    assert!(has_settings(&trip.workspace, &trip.old[0]));
    assert_eq!(library.photo_count().expect("count"), 6);
    assert_eq!(library.move_proposals().expect("proposals").len(), 1);
    let mut roots: Vec<PathBuf> = library
        .catalogued_folders()
        .expect("roots")
        .into_iter()
        .map(|folder| folder.root.path)
        .collect();
    roots.sort();
    assert_eq!(roots, vec![trip.local.clone(), trip.nas.clone()]);
    let local = library
        .folder_counts()
        .expect("counts")
        .into_iter()
        .find(|count| count.path == trip.local)
        .expect("local folder");
    assert!(local.folder_missing);

    // Redo is the same relink again.
    let again = library.relink(&targets(&trip), &trip.nas).expect("redo");
    assert_eq!(again.relinked.len(), 3);
    assert_eq!(library.photo_count().expect("count"), 3);
}

#[test]
fn a_relink_to_an_uncatalogued_folder_catalogues_it() {
    let workspace = Workspace::new("uncatalogued");
    let local = workspace.dir("local/Trip");
    let nas = workspace.dir("nas/Trip");
    let mut library = workspace.library();
    let old = scan(&mut library, &local, &[fake(&local, "a.raf", 101)], 1);
    scan_gone(&mut library, &local);
    let record = library
        .relink(
            &[RelinkTarget {
                id: old[0].clone(),
                path: nas.join("a.raf"),
                identity: identity(101, 5),
                fingerprint: None,
                merge: None,
            }],
            &nas,
        )
        .expect("relink");
    assert_eq!(record.catalogued.as_deref(), Some(nas.as_path()));
    let relinked = photo(&library, &old[0]);
    assert_eq!(relinked.path, nas.join("a.raf"));
    assert_eq!(
        relinked.fingerprint.as_deref(),
        Some("sha256-headtail-v1:101"),
        "the recorded fingerprint stays"
    );
    let roots: Vec<PathBuf> = library
        .catalogued_folders()
        .expect("roots")
        .into_iter()
        .map(|folder| folder.root.path)
        .collect();
    assert_eq!(roots, vec![nas.clone()]);
    library.undo_relink(&record).expect("undo");
    let roots: Vec<PathBuf> = library
        .catalogued_folders()
        .expect("roots")
        .into_iter()
        .map(|folder| folder.root.path)
        .collect();
    assert_eq!(roots, vec![local]);
}

#[test]
fn a_target_whose_place_holds_another_row_is_skipped() {
    let (trip, mut library) = trip(false);
    let mut targets = targets(&trip);
    targets[0].merge = None;
    let record = library.relink(&targets, &trip.nas).expect("relink");
    assert_eq!(record.skipped, 1);
    assert_eq!(record.relinked.len(), 2);
    assert_eq!(
        photo(&library, &trip.old[0]).availability,
        Availability::Missing
    );
}

#[test]
fn relink_subjects_are_the_absent_photos_below_the_folder() {
    let (trip, library) = trip(false);
    let (volume, relative) = library
        .folder_at(&trip.local)
        .expect("query")
        .expect("folder");
    let source = library.relink_folder(volume, &relative).expect("subjects");
    assert_eq!(source.path, trip.local);
    let names: Vec<String> = source
        .subjects
        .iter()
        .map(|subject| subject.relative_path())
        .collect();
    assert_eq!(names, ["a.raf", "b.raf", "Day 2/c.raf"]);
    assert_eq!(source.subjects[0].byte_size, Some(101));
    assert_eq!(
        source.subjects[0].capture_time.as_deref(),
        Some("2024-05-01T10:00:00")
    );
    // Locate… on two photos: relative to the folder holding both.
    let source = library
        .relink_photos(&[trip.old[2].clone(), trip.old[0].clone()])
        .expect("photos");
    assert_eq!(source.path, trip.local);
    assert_eq!(source.subjects.len(), 2);
    // Present photos are left alone.
    let source = library.relink_photos(&trip.new[..1]).expect("present");
    assert!(source.subjects.is_empty());
    let rows = library.rows_under(&trip.nas).expect("rows");
    assert_eq!(rows.len(), 3);
    let row = &rows[&trip.nas.join("Day 2/c.raf")];
    assert_eq!(row.id, trip.new[2]);
    assert!(!row.has_work);
    assert_eq!(row.capture_time.as_deref(), Some("2024-05-01T10:00:00"));
}

#[test]
fn removing_photos_from_the_catalog_is_undoable() {
    let (trip, mut library) = trip(false);
    let rome = keyword(&mut library, &trip.old[2]);
    let summary = library.removal_summary(&trip.old).expect("summary");
    assert_eq!(summary.photos, 3);
    assert_eq!(summary.keyworded, 1);
    assert_eq!(summary.culled, 2);
    assert_eq!(summary.developed, 1);
    assert_eq!(summary.collections, 1);
    let missing = library
        .missing_photos(&PhotoFilter::default())
        .expect("missing");
    assert_eq!(missing.len(), 3);
    let (volume, relative) = library
        .folder_at(&trip.local)
        .expect("query")
        .expect("folder");
    let roots = library
        .roots_within(volume, Some(&relative))
        .expect("roots");
    assert_eq!(roots.len(), 1);
    let removed = library.remove_photos(&trip.old, &roots).expect("remove");
    assert_eq!(removed.count, 3);
    assert_eq!(library.photo_count().expect("count"), 3);
    assert_eq!(library.missing_count().expect("count"), 0);
    assert!(library.move_proposals().expect("proposals").is_empty());
    assert_eq!(library.catalogued_folders().expect("roots").len(), 1);
    assert!(!has_settings(&trip.workspace, &trip.old[0]));

    assert_eq!(
        library
            .keyword_photos(rome, &PhotoFilter::default())
            .expect("keyword")
            .len(),
        0
    );

    assert_eq!(
        library.restore_removed(&removed).expect("restore").photos,
        3
    );
    assert_eq!(library.photo_count().expect("count"), 6);
    assert_eq!(photo(&library, &trip.old[2]).keywords.assigned, vec![rome]);
    assert_eq!(photo(&library, &trip.old[0]).culling.flag, Flag::Picked);
    assert!(has_settings(&trip.workspace, &trip.old[0]));
    assert_eq!(
        library
            .collection_photos(trip.collection, &PhotoFilter::default())
            .expect("members")
            .len(),
        2
    );
    assert_eq!(library.catalogued_folders().expect("roots").len(), 2);
    assert_eq!(library.move_proposals().expect("proposals").len(), 1);
}

/// Undoing Move to Trash (#316) restores only the photos whose files came
/// back from the Trash, each with everything keyed by it.
#[test]
fn some_removed_photos_can_be_put_back_without_the_others() {
    let (trip, mut library) = trip(false);
    let rome = keyword(&mut library, &trip.old[2]);
    let removed = library.remove_photos(&trip.old, &[]).expect("remove");
    assert_eq!(removed.count, 3);
    let some = removed.only(&[trip.old[0].clone(), trip.old[2].clone()]);
    assert_eq!(some.count, 2);
    assert_eq!(some.photos, [trip.old[0].clone(), trip.old[2].clone()]);
    assert_eq!(library.restore_removed(&some).expect("restore").photos, 2);
    assert_eq!(library.photo_count().expect("count"), 5);
    assert_eq!(photo(&library, &trip.old[0]).culling.flag, Flag::Picked);
    assert!(has_settings(&trip.workspace, &trip.old[0]));
    assert_eq!(photo(&library, &trip.old[2]).keywords.assigned, vec![rome]);
    assert!(
        library.photo(&trip.old[1]).expect("read").is_none(),
        "the other stays removed"
    );
    // The rest come back later on their own.
    let rest = removed.only(&[trip.old[1].clone()]);
    assert_eq!(library.restore_removed(&rest).expect("restore").photos, 1);
    assert_eq!(library.photo_count().expect("count"), 6);
}

/// A scan that listed the folder while a photo was away (moved to the
/// Trash or a share's holding folder) must not mark it missing once Undo
/// has put it back before the scan finishes.
#[test]
fn a_photo_put_back_during_a_scan_stays_online() {
    let workspace = Workspace::new("undo-mid-scan");
    let folder = workspace.dir("Shoot");
    let mut library = workspace.library();
    let files = [fake(&folder, "a.raf", 101), fake(&folder, "b.raf", 102)];
    let ids = scan(&mut library, &folder, &files, 1);
    let removed = library.remove_photos(&ids[..1], &[]).expect("remove");

    // The scan lists only b.raf: a.raf is away.
    let root = library.open_root(&folder).expect("root");
    let running = library.begin_scan(root.id).expect("scan");
    let source = SourceFile {
        path: files[1].path.clone(),
        identity: identity(files[1].size, 1),
    };
    library.register(running, &[source]).expect("register");

    assert_eq!(
        library.restore_removed(&removed).expect("restore").photos,
        1
    );
    let missing = library
        .finish_scan(running, ScanOutcome::Completed)
        .expect("finish");
    assert!(missing.is_empty(), "{missing:?}");
    assert_eq!(photo(&library, &ids[0]).availability, Availability::Online);

    // A later scan that does not find it still marks it missing.
    scan(&mut library, &folder, &files[1..], 1);
    assert_eq!(photo(&library, &ids[0]).availability, Availability::Missing);
}

#[test]
fn a_scan_between_the_file_move_and_catalog_removal_does_not_stale_the_snapshot() {
    let workspace = Workspace::new("scan-mid-move");
    let folder = workspace.dir("Shoot");
    let mut library = workspace.library();
    let files = [fake(&folder, "a.raf", 101), fake(&folder, "b.raf", 102)];
    let ids = scan(&mut library, &folder, &files, 1);

    // The file move has happened but the catalog removal has not.
    scan(&mut library, &folder, &files[1..], 1);
    assert_eq!(photo(&library, &ids[0]).availability, Availability::Missing);
    let held = [(ids[0].clone(), "holding record".to_owned())];
    let removed = library
        .remove_photos_into_holding(&ids[..1], &held, &ids[..1])
        .expect("hold");
    assert_eq!(library.restore_trashed(&removed).expect("undo").photos, 1);
    assert_eq!(photo(&library, &ids[0]).availability, Availability::Online);

    scan(&mut library, &folder, &files[1..], 1);
    library
        .remove_photos_into_holding(&ids[..1], &held, &ids[..1])
        .expect("hold again");
    assert_eq!(
        library
            .finish_held_photo(&ids[0], None, true, false)
            .expect("put back from Deleted Photos")
            .photos,
        1
    );
    assert_eq!(photo(&library, &ids[0]).availability, Availability::Online);
}

/// A walk can list a file, then Move to Trash moves it and removes its
/// photo, then the walk registers it as a new photo. The scan drops such a
/// row once it sees the file is gone; an older photo is never dropped.
#[test]
fn a_scan_forgets_only_the_new_rows_it_made_for_vanished_files() {
    let workspace = Workspace::new("forget-vanished");
    let folder = workspace.dir("Shoot");
    let mut library = workspace.library();
    let files = [fake(&folder, "a.raf", 101), fake(&folder, "b.raf", 102)];
    let ids = scan(&mut library, &folder, &files[..1], 1);
    // A later scan starts in a later millisecond than a.raf was created.
    std::thread::sleep(std::time::Duration::from_millis(5));
    let root = library.open_root(&folder).expect("root");
    let running = library.begin_scan(root.id).expect("scan");
    let sources: Vec<SourceFile> = files
        .iter()
        .map(|file| SourceFile {
            path: file.path.clone(),
            identity: identity(file.size, 2),
        })
        .collect();
    let registered = library.register(running, &sources).expect("register");
    let all: Vec<PhotoId> = registered
        .iter()
        .map(|entry| entry.photo.id.clone())
        .collect();
    assert!(registered.iter().all(|entry| entry.needs_index));
    assert_eq!(library.forget_vanished(running, &all).expect("forget"), 1);
    assert!(
        library.photo(&ids[0]).expect("read").is_some(),
        "older photo stays"
    );
    assert!(library.photo(&all[1]).expect("read").is_none());
}

/// Remove from Catalog (#316) keeps a photo whose file stays out of later
/// scans; undo lets it in again with its work.
#[test]
fn a_photo_removed_from_the_catalog_stays_out_until_undone() {
    let workspace = Workspace::new("keep-out");
    let folder = workspace.dir("Shoot");
    let mut library = workspace.library();
    let files = [fake(&folder, "a.raf", 101), fake(&folder, "b.raf", 102)];
    let ids = scan(&mut library, &folder, &files, 1);
    library.set_flag(&ids[1..], Flag::Rejected).expect("reject");
    develop(&workspace, &ids[1]);

    let removed = library
        .remove_photos_keeping_files_out(&ids[1..], &[])
        .expect("remove");
    assert_eq!(removed.count, 1);
    assert_eq!(scan(&mut library, &folder, &files, 1), ids[..1]);
    assert_eq!(library.photo_count().expect("count"), 1);
    assert!(library.photo(&ids[1]).expect("query").is_none());

    let restored = library.restore_removed(&removed).expect("restore");
    assert_eq!(restored.photos, 1);
    assert!(restored.conflicts.is_empty());
    assert_eq!(photo(&library, &ids[1]).culling.flag, Flag::Rejected);
    assert!(has_settings(&workspace, &ids[1]));
    // Let in again: the next scan finds it as the same photo.
    assert_eq!(scan(&mut library, &folder, &files, 1), ids);
    assert_eq!(library.photo_count().expect("count"), 2);
}

/// Opening or adding the folder again lets in what an import left out,
/// but not the photos removed from the catalog: those come back through
/// undo, or when Import checks them.
#[test]
fn opening_the_folder_again_keeps_removed_photos_out() {
    let workspace = Workspace::new("reopen");
    let folder = workspace.dir("Shoot");
    let mut library = workspace.library();
    let files = [fake(&folder, "a.raf", 101), fake(&folder, "b.raf", 102)];
    let ids = scan(&mut library, &folder, &files, 1);
    let removed = library
        .remove_photos_keeping_files_out(&ids[1..], &[])
        .expect("remove");
    // c.raf was left unchecked by an Add import.
    let all = [
        fake(&folder, "a.raf", 101),
        fake(&folder, "b.raf", 102),
        fake(&folder, "c.raf", 103),
    ];
    let root = library.open_root(&folder).expect("root");
    let relative: String = Connection::open(workspace.catalog())
        .expect("raw")
        .query_row(
            "SELECT relative_path FROM library_roots WHERE id = ?1",
            [root.id.value()],
            |row| row.get(0),
        )
        .expect("relative");
    let scan_id = library.begin_scan(root.id).expect("scan");
    library
        .record_import_choice(
            scan_id,
            &catalog_sqlite::ImportChoice {
                folder: folder.clone(),
                unchecked: vec![all[2].path.clone()],
                ..Default::default()
            },
        )
        .expect("left out");
    assert_eq!(scan(&mut library, &folder, &all, 1), ids[..1]);

    assert!(
        library
            .include_left_out(root.volume, &relative)
            .expect("open the folder again")
    );
    let again = scan(&mut library, &folder, &all, 1);
    assert_eq!(again.len(), 2, "c.raf comes in, b.raf stays out");
    assert_eq!(again[0], ids[0]);
    let b = all[1].path.clone();
    assert!(
        library
            .import_excluded(std::slice::from_ref(&b))
            .expect("excluded")
            .contains(&b),
        "Import shows b.raf as left out before"
    );
    // Removing the whole folder from the catalog keeps b.raf's row; adding
    // it again still leaves b.raf out.
    let folder_removed = library.remove_photos(&again, &[root.id]).expect("folder");
    library
        .restore_removed(&folder_removed)
        .expect("folder back");
    assert_eq!(scan(&mut library, &folder, &all, 1).len(), 2);

    // Undo lets it in as the same photo.
    library.restore_removed(&removed).expect("undo");
    let undone = scan(&mut library, &folder, &all, 1);
    assert_eq!(undone.len(), 3);
    assert!(undone.contains(&ids[1]));
}

/// A library v13 catalog migrates through v14 (#326's `lightroom_develop`)
/// to v15, its import exclusions keeping the `import` origin.
#[test]
fn a_library_v13_catalog_migrates_through_v14_to_v15() {
    let workspace = Workspace::new("v13");
    let folder = workspace.dir("Shoot");
    let mut library = workspace.library();
    let all = [fake(&folder, "a.raf", 101), fake(&folder, "b.raf", 102)];
    let root = library.open_root(&folder).expect("root");
    let scan_id = library.begin_scan(root.id).expect("scan");
    library
        .record_import_choice(
            scan_id,
            &catalog_sqlite::ImportChoice {
                folder: folder.clone(),
                unchecked: vec![all[1].path.clone()],
                ..Default::default()
            },
        )
        .expect("left out");
    let ids = scan(&mut library, &folder, &all, 1);
    assert_eq!(ids.len(), 1);
    drop(library);
    let raw = Connection::open(workspace.catalog()).expect("raw");
    raw.execute_batch(common::DOWNGRADE_TO_V16)
        .expect("downgrade to v16");
    raw.execute_batch(
        "DROP TABLE photo_sidecars;
         ALTER TABLE photos DROP COLUMN import_file_culling;
         DROP INDEX lightroom_develop_import;
         DROP TABLE lightroom_develop;
         ALTER TABLE import_excluded DROP COLUMN origin;
         UPDATE catalog_components SET version = 13 WHERE component = 'library';",
    )
    .expect("downgrade to v13");
    drop(raw);

    let mut library = workspace.library();
    assert_eq!(
        library.library_component_version().expect("version"),
        LIBRARY_COMPONENT_VERSION
    );
    let backups = catalog_sqlite::catalog_backups(&workspace.catalog()).expect("backups");
    assert!(
        backups
            .iter()
            .any(|backup| backup.to_str().unwrap().ends_with("-before-library-v14")),
        "{backups:?}"
    );
    let raw = Connection::open(workspace.catalog()).expect("raw");
    let develop: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'lightroom_develop'",
            [],
            |row| row.get(0),
        )
        .expect("lightroom_develop");
    assert_eq!(develop, 1);
    let origins: Vec<String> = raw
        .prepare("SELECT origin FROM import_excluded")
        .expect("origins")
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(origins, ["import"]);
    drop(raw);
    // Still an import's exclusion: b.raf stays out of a scan.
    assert_eq!(scan(&mut library, &folder, &all, 1), ids);
}

/// Import checking a removed photo's file lets it in again.
#[test]
fn import_checking_a_removed_photo_lets_it_in() {
    let workspace = Workspace::new("checked");
    let folder = workspace.dir("Shoot");
    let mut library = workspace.library();
    let files = [fake(&folder, "a.raf", 101), fake(&folder, "b.raf", 102)];
    let ids = scan(&mut library, &folder, &files, 1);
    library
        .remove_photos_keeping_files_out(&ids[1..], &[])
        .expect("remove");
    let root = library.open_root(&folder).expect("root");
    // Include Subfolders lists everything, b.raf unchecked: it stays out.
    let b = files[1].path.clone();
    let choice = |checked: Vec<PathBuf>, unchecked: Vec<PathBuf>| catalog_sqlite::ImportChoice {
        folder: folder.clone(),
        subfolders: true,
        checked,
        unchecked,
        unlisted: Vec::new(),
    };
    let scan_id = library.begin_scan(root.id).expect("scan");
    library
        .record_import_choice(scan_id, &choice(Vec::new(), vec![b.clone()]))
        .expect("unchecked");
    assert_eq!(scan(&mut library, &folder, &files, 1), ids[..1]);
    let scan_id = library.begin_scan(root.id).expect("scan");
    library
        .record_import_choice(scan_id, &choice(vec![b.clone()], Vec::new()))
        .expect("checked");
    assert_eq!(scan(&mut library, &folder, &files, 1).len(), 2);
}

/// A removed photo whose place a scan catalogued again cannot come back;
/// undo says which.
#[test]
fn a_removed_photo_whose_place_is_taken_is_reported() {
    let workspace = Workspace::new("taken");
    let folder = workspace.dir("Shoot");
    let mut library = workspace.library();
    let files = [fake(&folder, "a.raf", 101)];
    let ids = scan(&mut library, &folder, &files, 1);
    let removed = library.remove_photos(&ids, &[]).expect("remove");
    let again = scan(&mut library, &folder, &files, 1);
    assert_ne!(again, ids, "Move to Trash's removal leaves no exclusion");

    let restored = library.restore_removed(&removed).expect("restore");
    assert_eq!(restored.photos, 0);
    assert_eq!(restored.conflicts, ["a.raf"]);
    assert_eq!(library.photo_count().expect("count"), 1);
}

/// Catalog costs for a 10,000-photo move: detection while recording the
/// NAS scan, grouping proposals, the relink transaction and its undo.
/// `cargo test --release -p catalog-sqlite --test relink -- --ignored
/// --nocapture` prints the times.
#[test]
#[ignore = "measurement: 20,000 catalogued photos"]
fn catalog_times_for_ten_thousand_moved_photos() {
    use std::time::Instant;
    let workspace = Workspace::new("10k");
    let local = workspace.dir("local/Trip");
    let nas = workspace.dir("nas/Trip");
    let mut library = workspace.library();
    let file = |folder: &Path, index: u64| {
        fake(
            &folder.join(format!("{:03}", index / 100)),
            &format!("DSCF{index:05}.RAF"),
            1_000_000 + index,
        )
    };
    let local_files: Vec<Fake> = (0..10_000).map(|index| file(&local, index)).collect();
    let nas_files: Vec<Fake> = (0..10_000).map(|index| file(&nas, index)).collect();
    let old = scan(&mut library, &local, &local_files, 1);
    library.set_rating(&old, 3).expect("rate");
    let started = Instant::now();
    scan_gone(&mut library, &local);
    let missing = started.elapsed();
    let started = Instant::now();
    let new = scan(&mut library, &nas, &nas_files, 2);
    let detect = started.elapsed();
    let started = Instant::now();
    let proposals = library.move_proposals().expect("proposals");
    let propose = started.elapsed();
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].photos.len(), 10_000);
    let started = Instant::now();
    let (volume, relative) = library.folder_at(&local).expect("query").expect("folder");
    let source = library.relink_folder(volume, &relative).expect("subjects");
    let rows = library.rows_under(&nas).expect("rows");
    let gather = started.elapsed();
    assert_eq!(source.subjects.len(), 10_000);
    assert_eq!(rows.len(), 10_000);
    let targets: Vec<RelinkTarget> = old
        .iter()
        .zip(&new)
        .zip(&nas_files)
        .map(|((old, new), file)| RelinkTarget {
            id: old.clone(),
            path: file.path.clone(),
            identity: identity(file.size, 2),
            fingerprint: None,
            merge: Some(new.clone()),
        })
        .collect();
    let started = Instant::now();
    let record = library.relink(&targets, &nas).expect("relink");
    let relink = started.elapsed();
    assert_eq!(record.relinked.len(), 10_000);
    let started = Instant::now();
    library.undo_relink(&record).expect("undo");
    let undo = started.elapsed();
    let ms = |duration: std::time::Duration| duration.as_secs_f64() * 1000.0;
    eprintln!(
        "10,000 moved photos: marking missing {:.0} ms, NAS scan with detection {:.0} ms, \
         proposals {:.0} ms, subjects and rows {:.0} ms, relink {:.0} ms, undo {:.0} ms",
        ms(missing),
        ms(detect),
        ms(propose),
        ms(gather),
        ms(relink),
        ms(undo)
    );
}
