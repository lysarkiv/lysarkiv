use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::SystemTime;

use catalog_sqlite::{ColorLabel, FileIdentity, Flag, Library, ScanOutcome, SourceFile};
use lightroom_import::{
    Catalog, Field, Found, Plan, Policy, ReadError, color_label, read_only_uri, synthetic,
};
use photo_metadata::{DescriptiveEdits, EditField};

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        // A space, a non-ASCII letter and `#` exercise the read-only URI.
        let path = std::env::temp_dir().join(format!(
            "lightroom import Ø #{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical"))
    }

    fn library(&self) -> Library {
        Library::open(&self.0.join("pwl.sqlite3")).expect("library")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every file under `directory` with its bytes and modification time.
fn snapshot(directory: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(directory).expect("list") {
        let path = entry.expect("entry").path();
        if path.is_file() {
            let modified = fs::metadata(&path)
                .and_then(|m| m.modified())
                .expect("mtime");
            files.insert(path.clone(), (fs::read(&path).expect("read"), modified));
        }
    }
    files
}

fn field(report: &lightroom_import::Report, field: Field) -> (u64, u64, u64) {
    let line = report
        .fields
        .iter()
        .find(|line| line.field == field)
        .expect("field");
    (line.in_lightroom, line.conflicts, line.will_change)
}

#[test]
fn reading_never_touches_the_catalog_or_its_lock_file() {
    let workspace = Workspace::new("readonly");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let lock = fixture.catalog.with_file_name("Synthetic.lrcat.lock");
    fs::write(&lock, b"lightroom is running").expect("lock");
    let before = snapshot(&workspace.0);
    let mut permissions = fs::metadata(&fixture.catalog).expect("meta").permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&fixture.catalog, permissions.clone()).expect("read-only");

    let catalog = Catalog::read(&fixture.catalog).expect("read");
    assert_eq!(
        snapshot(&workspace.0),
        before,
        "no file changed or appeared"
    );
    assert_eq!(catalog.images.len(), 7);
    assert_eq!(catalog.id.as_deref(), Some("PWL-SYNTHETIC-CATALOG"));
    assert_eq!(catalog.version.as_deref(), Some("1500000"));
    assert_eq!(catalog.warnings.len(), 1);
    assert!(catalog.warnings[0].contains("Synthetic.lrcat.lock"));

    let mut library = workspace.library();
    let mut plan = Plan::new(catalog, &library).expect("plan");
    let moved = plan
        .roots
        .iter()
        .position(|root| !root.folder_found)
        .expect("moved root");
    plan.remap(moved, Some(fixture.moved.clone()), &library)
        .expect("remap");
    plan.apply(Policy::FillEmpty, &mut library).expect("apply");
    assert_eq!(
        snapshot(&workspace.0).get(&fixture.catalog),
        before.get(&fixture.catalog)
    );
    assert_eq!(snapshot(&workspace.0).get(&lock), before.get(&lock));
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&fixture.catalog, permissions).expect("writable");
}

#[test]
fn the_catalog_reads_as_recorded() {
    let workspace = Workspace::new("read");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let catalog = Catalog::read(&fixture.catalog).expect("read");
    let image = |id: i64| {
        catalog
            .images
            .iter()
            .find(|image| image.id == id)
            .expect("image")
    };
    let harbour = image(1);
    assert_eq!(harbour.path_from_root, "2024/harbour.raf");
    assert_eq!(harbour.file_name(), "harbour.raf");
    assert_eq!(harbour.uuid, "00000000-0000-4000-8000-000000000001");
    assert_eq!((harbour.pick, harbour.rating), (1, 3));
    assert_eq!(harbour.label, "Red");
    assert_eq!(harbour.title.as_deref(), Some("Harbour lights"));
    assert_eq!(harbour.caption.as_deref(), Some("Nyhavn at dusk"));
    assert_eq!(harbour.creator.as_deref(), Some("Synthetic Photographer"));
    assert_eq!(
        harbour.copyright.as_deref(),
        Some("© Synthetic Photographer")
    );
    assert_eq!(
        harbour.keywords,
        vec![
            vec![
                "Places".to_owned(),
                "Denmark".to_owned(),
                "Copenhagen".to_owned()
            ],
            vec!["Holiday".to_owned()],
        ]
    );
    assert_eq!(
        harbour.collections,
        vec!["Quick Collection", "Trips/Copenhagen"]
    );
    assert_eq!(image(2).pick, -1);
    assert_eq!(image(2).rating, 0);
    assert_eq!(image(2).title, None);
    assert_eq!(image(3).extension, "PEF");
    assert_eq!(image(6).master, Some(1));
    assert_eq!(image(6).copy_name.as_deref(), Some("Copy 1"));
    assert_eq!(image(7).title.as_deref(), Some("The old house"));
    assert_eq!(catalog.collections.collections, 2);
    assert_eq!(catalog.collections.sets, 1);
    assert_eq!(catalog.collections.smart, 1);
    assert_eq!(catalog.collections.other, 0);
}

#[test]
fn the_dry_run_counts_matches_remaps_and_fields() {
    let workspace = Workspace::new("plan");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let library = workspace.library();
    let catalog = Catalog::read(&fixture.catalog).expect("read");
    let mut plan = Plan::new(catalog, &library).expect("plan");
    let report = plan.report(Policy::FillEmpty);
    assert_eq!(report.lightroom_images, 7);
    assert_eq!(report.virtual_copies, 1);
    assert_eq!(report.unsupported, vec![("jpg".to_owned(), 1)]);
    assert_eq!(report.importable, 5);
    assert_eq!(report.matched_on_disk, 3);
    assert_eq!(report.missing, 2);
    assert_eq!(report.new_photos, 3);
    assert_eq!(report.roots.len(), 2);
    assert_eq!(field(&report, Field::Rating), (2, 0, 2));
    assert_eq!(field(&report, Field::Flag), (2, 0, 2));
    assert_eq!(field(&report, Field::Label), (2, 0, 2));
    assert_eq!(field(&report, Field::Keywords), (2, 0, 2));
    assert_eq!(field(&report, Field::Title), (1, 0, 1));
    assert_eq!(report.photos_changing, 3);
    assert_eq!(report.hierarchical_keywords, 1);
    assert_eq!(report.photos_in_collections, 1);
    let labels: Vec<_> = report
        .labels
        .iter()
        .map(|label| (label.name.as_str(), label.color, label.photos))
        .collect();
    assert!(labels.contains(&("Client A", None, 1)));
    assert!(labels.contains(&("Good to Use", Some(ColorLabel::Green), 1)));
    assert!(labels.contains(&("Red", Some(ColorLabel::Red), 1)));

    let moved = plan
        .reported_roots()
        .into_iter()
        .find(|&root| !plan.roots[root].folder_found)
        .expect("moved root");
    assert_eq!(
        plan.catalog.roots[plan.roots[moved].root].absolute_path,
        fixture.moved_root
    );
    plan.remap(moved, Some(fixture.moved.clone()), &library)
        .expect("remap");
    let report = plan.report(Policy::FillEmpty);
    assert_eq!(report.matched_on_disk, 4);
    assert_eq!(report.missing, 1);
    assert_eq!(field(&report, Field::Title), (2, 0, 2));
    let old = plan
        .matches()
        .find(|found| found.path.ends_with("2023/old.raf"))
        .expect("old");
    assert_eq!(old.path, fixture.moved.join("2023/old.raf"));
    plan.remap(moved, None, &library).expect("reset");
    assert_eq!(plan.report(Policy::FillEmpty).missing, 2);
}

/// Registers `harbour.raf` and `beach.raf` with values of our own.
fn library_with_our_values(workspace: &Workspace, fixture: &synthetic::Fixture) -> Library {
    let mut library = workspace.library();
    let root = library.open_root(&fixture.root).expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let files: Vec<SourceFile> = ["2024/harbour.raf", "2024/beach.raf"]
        .iter()
        .enumerate()
        .map(|(index, name)| SourceFile {
            path: fixture.root.join(name),
            identity: FileIdentity {
                byte_size: 18,
                modified_ns: index as i64,
                change_token: format!("t{index}"),
            },
        })
        .collect();
    let ids: Vec<_> = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    library.set_rating(&ids[0..1], 1).expect("rate");
    let mut edits = DescriptiveEdits::default();
    edits.set_text(EditField::Caption, "Our caption");
    library
        .set_descriptive_edits(&[(ids[0].clone(), edits)])
        .expect("edit");
    library
}

fn harbour(library: &Library, fixture: &synthetic::Fixture) -> catalog_sqlite::LibraryPhoto {
    let (id, _) = library
        .photo_states(&[fixture.root.join("2024/harbour.raf")])
        .expect("states")
        .remove(0)
        .expect("known");
    library.photo(&id).expect("query").expect("photo")
}

fn effective(photo: &catalog_sqlite::LibraryPhoto) -> photo_metadata::Descriptive {
    photo
        .descriptive
        .as_deref()
        .map(|record| record.effective().clone())
        .unwrap_or_default()
}

#[test]
fn fill_empty_keeps_our_values_and_fills_the_rest() {
    let workspace = Workspace::new("fill");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = library_with_our_values(&workspace, &fixture);
    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    let report = plan.report(Policy::FillEmpty);
    assert_eq!(field(&report, Field::Rating), (2, 1, 1));
    assert_eq!(field(&report, Field::Caption), (2, 1, 1));
    assert_eq!(report.photos_with_conflicts, 1);
    assert_eq!(report.new_photos, 1);

    let applied = plan.apply(Policy::FillEmpty, &mut library).expect("apply");
    assert_eq!(applied.outcome.linked.len(), 3);
    assert_eq!(applied.outcome.created.len(), 1);
    let photo = harbour(&library, &fixture);
    assert_eq!(photo.culling.rating, 1);
    assert_eq!(photo.culling.flag, Flag::Picked);
    assert_eq!(photo.culling.color_label, ColorLabel::Red);
    assert!(photo.culling.reviewed);
    let descriptive = effective(&photo);
    assert_eq!(descriptive.caption.as_deref(), Some("Our caption"));
    assert_eq!(descriptive.title.as_deref(), Some("Harbour lights"));
    assert_eq!(descriptive.keywords, vec!["Copenhagen", "Holiday"]);
    assert_eq!(descriptive.creators, vec!["Synthetic Photographer"]);

    let links = library.lightroom_links(&photo.id).expect("links");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].image.image_id, 1);
    assert_eq!(
        links[0].image.image_uuid,
        "00000000-0000-4000-8000-000000000001"
    );
    assert_eq!(
        links[0].image.keyword_paths,
        vec!["Places|Denmark|Copenhagen", "Holiday"]
    );
    assert_eq!(
        links[0].image.collections,
        vec!["Quick Collection", "Trips/Copenhagen"]
    );
    let records = library.lightroom_imports().expect("imports");
    assert_eq!(records[0].import.policy, "fill-empty");
    let summary: serde_json::Value =
        serde_json::from_str(&records[0].import.summary_json).expect("summary");
    assert_eq!(summary["virtual_copies_skipped"], 1);
    assert!(
        summary["label_mapping"]
            .as_array()
            .expect("labels")
            .iter()
            .any(|label| label["lightroom"] == "Client A" && label["color"].is_null())
    );

    // Undo restores every photo in one step.
    let before: Vec<_> = applied
        .outcome
        .changes
        .iter()
        .map(|change| (change.id.clone(), change.before.clone()))
        .collect();
    library
        .restore_lightroom_import(applied.outcome.import, true, &before)
        .expect("undo");
    let photo = harbour(&library, &fixture);
    assert_eq!(photo.culling.flag, Flag::Unflagged);
    assert_eq!(effective(&photo).title, None);
    assert_eq!(effective(&photo).caption.as_deref(), Some("Our caption"));
}

#[test]
fn take_lightroom_replaces_and_keep_ours_skips_conflicting_photos() {
    let workspace = Workspace::new("policies");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = library_with_our_values(&workspace, &fixture);
    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");

    let keep = plan.report(Policy::KeepOurs);
    assert_eq!(field(&keep, Field::Flag).2, 1, "only beach is flagged");
    assert_eq!(field(&keep, Field::Rating).2, 1, "forest only");
    let take = plan.report(Policy::TakeLightroom);
    assert_eq!(field(&take, Field::Rating).2, 2);
    assert_eq!(field(&take, Field::Caption).2, 2);

    plan.apply(Policy::KeepOurs, &mut library)
        .expect("keep ours");
    let photo = harbour(&library, &fixture);
    assert_eq!(photo.culling.flag, Flag::Unflagged);
    assert_eq!(photo.culling.rating, 1);
    assert_eq!(effective(&photo).title, None);

    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    plan.apply(Policy::TakeLightroom, &mut library)
        .expect("take lightroom");
    let photo = harbour(&library, &fixture);
    assert_eq!(photo.culling.rating, 3);
    assert_eq!(effective(&photo).caption.as_deref(), Some("Nyhavn at dusk"));
    assert_eq!(library.lightroom_imports().expect("imports").len(), 2);
}

#[test]
fn an_offline_photo_this_catalog_knows_is_matched() {
    let workspace = Workspace::new("offline");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = library_with_our_values(&workspace, &fixture);
    let harbour_path = fixture.root.join("2024/harbour.raf");
    fs::remove_file(&harbour_path).expect("unplug");
    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    let found = plan
        .matches()
        .find(|found| found.path == harbour_path)
        .expect("matched");
    assert_eq!(found.found, Found::Catalog);
    let report = plan.report(Policy::FillEmpty);
    assert_eq!(report.matched_in_catalog, 1);
    assert_eq!(report.matched_on_disk, 2);
    plan.apply(Policy::FillEmpty, &mut library).expect("apply");
    assert_eq!(harbour(&library, &fixture).culling.flag, Flag::Picked);
}

#[test]
fn other_files_are_refused() {
    let workspace = Workspace::new("refused");
    let text = workspace.0.join("notes.lrcat");
    fs::write(&text, b"not a database at all, just some text here").expect("text");
    assert!(matches!(
        Catalog::read(&text),
        Err(ReadError::NotLightroom(_))
    ));
    let empty = workspace.0.join("empty.lrcat");
    rusqlite::Connection::open(&empty)
        .expect("db")
        .execute_batch("CREATE TABLE something (id INTEGER);")
        .expect("table");
    assert!(matches!(
        Catalog::read(&empty),
        Err(ReadError::NotLightroom(_))
    ));
    assert!(matches!(
        Catalog::read(&workspace.0.join("absent.lrcat")),
        Err(ReadError::Io(_))
    ));
}

#[test]
fn the_uri_escapes_the_path_and_is_immutable() {
    assert_eq!(
        read_only_uri(Path::new("/Users/me/Lightroom Ø/#1?.lrcat")),
        "file:/Users/me/Lightroom%20%C3%98/%231%3F.lrcat?immutable=1"
    );
    assert_eq!(color_label("Purple"), Some(ColorLabel::Purple));
    assert!(Policy::from_id(Policy::default().id()) == Some(Policy::FillEmpty));
}
