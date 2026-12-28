use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::SystemTime;

use catalog_sqlite::{
    ColorLabel, FileIdentity, Flag, KeywordTarget, Library, LinkedPath, ScanOutcome, SourceFile,
};
use lightroom_import::{
    Backfill, Catalog, CollectionKind, Field, Found, Plan, Policy, ReadError, color_label,
    read_only_uri, synthetic,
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
        Library::open(&self.0.join("archive.sqlite3")).expect("library")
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
#[ignore = "manual timing of a 142k-image synthetic import"]
fn measure_142k_write_phase() {
    let workspace = Workspace::new("142k-write");
    let fixture = synthetic::create_large(&workspace.0.join("source"), 142_416).unwrap();
    let mut library = workspace.library();
    let plan = Plan::new(Catalog::read(&fixture.catalog).unwrap(), &library).unwrap();
    let started = std::cell::Cell::new(None);
    let report = |update: lightroom_import::ReadProgress| {
        if update.step == "Writing photos to the archive" && started.get().is_none() {
            started.set(Some(std::time::Instant::now()));
        }
    };
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let observer = lightroom_import::ReadObserver::new(&cancelled, &report);
    let applied = plan
        .apply_with_observed(Policy::default(), false, None, &mut library, &observer)
        .unwrap();
    let elapsed = started.get().expect("write phase").elapsed();
    println!(
        "142416 synthetic images: write through commit {:.3}s; {} links, {} created photos \
         (shared originals; not an SMB or unique-original benchmark)",
        elapsed.as_secs_f64(),
        applied.outcome.linked.len(),
        applied.outcome.created.len(),
    );
    assert_eq!(library.lightroom_imports().unwrap().len(), 1);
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
    assert_eq!(catalog.id.as_deref(), Some("LYSARKIV-SYNTHETIC-CATALOG"));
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
    plan.apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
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
    let keywords: Vec<Vec<String>> = harbour
        .keywords
        .iter()
        .map(|index| catalog.keyword_path(*index))
        .collect();
    assert_eq!(
        keywords,
        vec![vec!["Places", "Denmark", "Copenhagen"], vec!["Holiday"]]
    );
    let collections: Vec<String> = harbour
        .collections
        .iter()
        .map(|index| catalog.collection_path(*index).join("/"))
        .collect();
    assert_eq!(collections, vec!["Trips/Copenhagen", "Quick Collection"]);
    assert_eq!(image(2).pick, -1);
    assert_eq!(image(2).rating, 0);
    assert_eq!(image(2).title, None);
    assert_eq!(image(3).extension, "PEF");
    assert_eq!(image(6).master, Some(1));
    assert_eq!(image(6).copy_name.as_deref(), Some("Copy 1"));
    assert_eq!(image(7).title.as_deref(), Some("The old house"));
    assert_eq!(catalog.collections.collections, 4);
    assert_eq!(catalog.collections.sets, 2);
    assert_eq!(catalog.collections.smart, 2);
    assert_eq!(catalog.collections.other, 0);

    // The trees: parents first, Lightroom's unnamed root left out.
    let keyword = |name: &str| {
        catalog
            .keywords
            .iter()
            .position(|keyword| keyword.name == name)
            .expect("keyword")
    };
    for (index, keyword) in catalog.keywords.iter().enumerate() {
        assert!(keyword.parent.is_none_or(|parent| parent < index));
    }
    assert_eq!(catalog.keywords.len(), 8);
    let copenhagen = &catalog.keywords[keyword("Copenhagen")];
    assert_eq!(copenhagen.synonyms, vec!["København"]);
    assert_eq!(copenhagen.images, 1);
    let flags = copenhagen.flags.expect("flags");
    assert!(flags.export && flags.parents && flags.synonyms);
    assert!(
        !catalog.keywords[keyword("Holiday")]
            .flags
            .expect("flags")
            .export
    );
    assert_eq!(catalog.keywords[keyword("Holiday")].images, 3);
    assert_eq!(catalog.keywords[keyword("Unused")].images, 0);
    assert_eq!(
        catalog.keyword_path(keyword("Mouritz/Hørslev")),
        vec!["Places", "Mouritz/Hørslev"]
    );
    let collection = |name: &str| {
        catalog
            .sets_and_collections
            .iter()
            .position(|collection| collection.name == name)
            .expect("collection")
    };
    assert_eq!(
        catalog.collection_path(collection("S/H")),
        vec!["Trips", "Archive", "S/H"]
    );
    assert_eq!(
        catalog.sets_and_collections[collection("Quick Collection")].kind,
        CollectionKind::Quick
    );
    assert_eq!(catalog.sets_and_collections[collection("Empty")].images, 0);
    let smart = &catalog.sets_and_collections[collection("Five Stars")];
    assert_eq!(smart.kind, CollectionKind::Smart);
    assert_eq!(smart.rules.len(), 1);
    assert_eq!(smart.rules[0].to_string(), "rating >= 5");

    // The backfill's read: the trees only, as read-only.
    let trees = Catalog::read_trees(&fixture.catalog).expect("trees");
    assert!(trees.images.is_empty());
    assert_eq!(trees.keywords, catalog.keywords);
    assert_eq!(
        trees.sets_and_collections.len(),
        catalog.sets_and_collections.len()
    );
}

#[test]
fn the_dry_run_counts_matches_remaps_and_fields() {
    let workspace = Workspace::new("plan");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let library = workspace.library();
    let catalog = Catalog::read(&fixture.catalog).expect("read");
    let mut plan = Plan::new(catalog, &library).expect("plan");
    let report = plan.report(Policy::FillEmpty, false);
    assert_eq!(report.lightroom_images, 7);
    assert_eq!(report.virtual_copies, 1);
    let [copy] = report.copies.as_slice() else {
        panic!("{:?}", report.copies)
    };
    assert_eq!(copy.name, "Copy 1");
    let details = copy.detail();
    assert!(details.contains("Rating: 4★; master: 3★"), "{details}");
    assert!(details.contains("Purple; master: Red"), "{details}");
    assert!(details.contains("Mouritz/Hørslev"), "{details}");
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
    assert_eq!(report.photos_in_collections, 2);
    let tree = &report.tree;
    assert_eq!(tree.keywords_applied, 4);
    assert_eq!(tree.keywords_unused, 2);
    assert_eq!(tree.keywords_with_synonyms, 1);
    assert_eq!(tree.depth, 3);
    assert_eq!(
        tree.renamed_keywords,
        vec![("A|B".to_owned(), "A-B".to_owned())]
    );
    assert_eq!(
        (tree.sets, tree.collections, tree.empty_collections),
        (2, 4, 1)
    );
    assert_eq!(tree.quick_photos, 1);
    assert_eq!(tree.memberships_not_imported, 1, "gone.raf");
    assert_eq!(tree.smart_imported, vec!["Five Stars".to_owned()]);
    assert_eq!(tree.smart_skipped.len(), 1);
    assert_eq!(tree.smart_skipped[0].0, "Trips \u{203a} Located");
    assert_eq!(
        tree.smart_skipped[0].1.to_string(),
        "hasGPSData == true (GPS data is not kept here)"
    );
    assert_eq!(tree.placement.smart_created, 1);
    assert_eq!(tree.placement.keywords_created, 6);
    assert_eq!(tree.placement.sets_created, 2);
    assert_eq!(tree.placement.collections_created, 4);
    assert_eq!(tree.placement.memberships_added, 4);
    let with_unused = plan.report(Policy::FillEmpty, true).tree;
    assert!(with_unused.unused_included);
    assert_eq!(with_unused.placement.keywords_created, 8);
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
    let report = plan.report(Policy::FillEmpty, false);
    assert_eq!(report.matched_on_disk, 4);
    assert_eq!(report.missing, 1);
    assert_eq!(field(&report, Field::Title), (2, 0, 2));
    let old = plan
        .matches()
        .find(|found| found.path.ends_with("2023/old.raf"))
        .expect("old");
    assert_eq!(old.path, fixture.moved.join("2023/old.raf"));
    plan.remap(moved, None, &library).expect("reset");
    assert_eq!(plan.report(Policy::FillEmpty, false).missing, 2);
}

#[test]
fn a_copy_follows_its_master_not_its_own_path() {
    let workspace = Workspace::new("copy remap");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = workspace.library();
    rusqlite::Connection::open(&fixture.catalog)
        .expect("source")
        .execute(
            "UPDATE Adobe_images SET rootFile = 0 WHERE id_local = 6",
            [],
        )
        .expect("copy without a separate file");
    let mut catalog = Catalog::read(&fixture.catalog).expect("read");
    let copy = catalog
        .images
        .iter_mut()
        .find(|image| image.id == 6)
        .expect("copy");
    // Its recorded file is still harbour.raf, which is on disk; the master
    // id instead points to the photo under the moved root.
    copy.master = Some(7);
    copy.copy_name = None;
    let mut plan = Plan::new(catalog, &library).expect("plan");
    assert!(plan.report(Policy::FillEmpty, false).copies.is_empty());
    let moved = plan
        .reported_roots()
        .into_iter()
        .find(|&root| !plan.roots[root].folder_found)
        .expect("moved root");
    plan.remap(moved, Some(fixture.moved.clone()), &library)
        .expect("remap master");
    let applied = plan
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("import");
    assert_eq!(applied.report.copies.len(), 1);
    assert_eq!(applied.outcome.created.len(), 4, "only the originals");
    let harbour = harbour(&library, &fixture);
    assert_eq!(
        library
            .versions(&harbour.id)
            .expect("harbour versions")
            .len(),
        1
    );
    let (master, _) = library
        .photo_states(&[fixture.moved.join("2023/old.raf")])
        .expect("state")
        .pop()
        .flatten()
        .expect("master");
    let versions = library.versions(&master).expect("master versions");
    assert_eq!(
        versions
            .iter()
            .map(|version| version.name.as_str())
            .collect::<Vec<_>>(),
        ["Original", "Copy 1"]
    );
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
    let report = plan.report(Policy::FillEmpty, false);
    assert_eq!(field(&report, Field::Rating), (2, 1, 1));
    assert_eq!(field(&report, Field::Caption), (2, 1, 1));
    assert_eq!(report.photos_with_conflicts, 1);
    assert_eq!(report.new_photos, 1);

    let applied = plan
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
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
    assert_eq!(
        keyword_paths(&library, &fixture, "2024/harbour.raf"),
        vec![
            "Holiday",
            "Places › Denmark › Copenhagen",
            "Places › Mouritz/Hørslev"
        ]
    );
    assert_eq!(descriptive.creators, vec!["Synthetic Photographer"]);

    let links = library.lightroom_links(&photo.id).expect("links");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].image.image_id, 1);
    assert_eq!(
        links[0].image.image_uuid,
        "00000000-0000-4000-8000-000000000001"
    );
    let paths = |linked: &[LinkedPath]| -> Vec<String> {
        linked
            .iter()
            .map(|linked| linked.path.join(" › "))
            .collect()
    };
    assert_eq!(
        paths(&links[0].image.keywords),
        vec!["Places › Denmark › Copenhagen", "Holiday"]
    );
    assert_eq!(links[0].image.keywords[0].id, Some(43));
    assert_eq!(
        paths(&links[0].image.collections),
        vec!["Trips › Copenhagen", "Quick Collection"]
    );
    assert!(!links[0].image.legacy);
    let collections = library.collections().expect("collections");
    let named = |name: &str| {
        collections
            .iter()
            .find(|collection| collection.name == name)
            .unwrap_or_else(|| panic!("{name}"))
    };
    assert_eq!(named("Quick Collection (Lightroom)").parent, None);
    assert_eq!(named("Quick Collection (Lightroom)").photos, 1);
    assert_eq!(named("Empty").photos, 0);
    assert_eq!(named("S/H").parent, Some(named("Archive").id));
    assert_eq!(named("S/H").photos, 1);
    let five = named("Five Stars");
    assert_eq!(five.kind, catalog_sqlite::CollectionKind::Smart);
    assert_eq!(five.parent, None);
    assert_eq!(
        library.smart_rules(five.id).expect("rules").encode(),
        r#"{"match":"all","rules":[{"field":"rating","op":"gte","value":5}],"version":1}"#
    );
    assert!(
        !collections
            .iter()
            .any(|collection| collection.name == "Located")
    );
    let versions = library.versions(&photo.id).expect("versions");
    let [original, copy] = versions.as_slice() else {
        panic!("{versions:?}")
    };
    assert!(original.current && !copy.current);
    assert_eq!(copy.name, "Copy 1");
    let connection =
        rusqlite::Connection::open(workspace.0.join("archive.sqlite3")).expect("catalog");
    let members = |name| {
        let mut query = connection.prepare(
            "SELECT version_id FROM collection_photos WHERE collection_id = ?1 ORDER BY version_id",
        ).expect("members");
        query
            .query_map([named(name).id.value()], |row| row.get::<_, String>(0))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("ids")
    };
    assert_eq!(
        members("Copenhagen"),
        [original.id.as_str(), copy.id.as_str()]
    );
    assert_eq!(
        members("Quick Collection (Lightroom)"),
        [original.id.as_str()]
    );
    let records = library.lightroom_imports().expect("imports");
    assert_eq!(records[0].import.policy, "fill-empty");
    let summary: serde_json::Value =
        serde_json::from_str(&records[0].import.summary_json).expect("summary");
    assert_eq!(summary["schema"], 3);
    assert_eq!(summary["virtual_copies_imported"], 1);
    assert_eq!(summary["virtual_copies_skipped"], 0);
    assert_eq!(summary["virtual_copy_details"][0]["name"], "Copy 1");
    assert_eq!(summary["keywords"]["created"], 6);
    assert_eq!(
        summary["collections"]["smart_skipped"][0]["first_rule"],
        "hasGPSData == true"
    );
    assert_eq!(summary["collections"]["smart_imported"][0], "Five Stars");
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
        .restore_lightroom_import(
            applied.outcome.import,
            true,
            &before,
            &applied.outcome.tree,
            &applied.outcome.develop,
        )
        .expect("undo");
    let photo = harbour(&library, &fixture);
    assert_eq!(photo.culling.flag, Flag::Unflagged);
    assert_eq!(effective(&photo).title, None);
    assert_eq!(effective(&photo).caption.as_deref(), Some("Our caption"));
    assert!(keyword_paths(&library, &fixture, "2024/harbour.raf").is_empty());
    assert!(library.version(&copy.id).expect("copy").is_none());
    assert!(library.keyword_tree().expect("tree").is_empty());
    let left: Vec<_> = library
        .collections()
        .expect("collections")
        .into_iter()
        .filter(|collection| collection.kind != catalog_sqlite::CollectionKind::Quick)
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

fn keyword_paths(library: &Library, fixture: &synthetic::Fixture, file: &str) -> Vec<String> {
    let (_, state) = library
        .photo_states(&[fixture.root.join(file)])
        .expect("states")
        .remove(0)
        .expect("known");
    let mut paths: Vec<String> = state
        .keywords
        .iter()
        .map(|keyword| keyword.path.join(" › "))
        .collect();
    paths.sort();
    paths
}

#[test]
fn take_lightroom_replaces_and_keep_ours_skips_conflicting_photos() {
    let workspace = Workspace::new("policies");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = library_with_our_values(&workspace, &fixture);
    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");

    let keep = plan.report(Policy::KeepOurs, false);
    assert_eq!(field(&keep, Field::Flag).2, 1, "only beach is flagged");
    assert_eq!(field(&keep, Field::Rating).2, 1, "forest only");
    let take = plan.report(Policy::TakeLightroom, false);
    assert_eq!(field(&take, Field::Rating).2, 2);
    assert_eq!(field(&take, Field::Caption).2, 2);

    plan.apply(Policy::KeepOurs, false, &mut library)
        .expect("keep ours");
    let photo = harbour(&library, &fixture);
    assert_eq!(photo.culling.flag, Flag::Unflagged);
    assert_eq!(photo.culling.rating, 1);
    assert_eq!(effective(&photo).title, None);

    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    plan.apply(Policy::TakeLightroom, false, &mut library)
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
    let report = plan.report(Policy::FillEmpty, false);
    assert_eq!(report.matched_in_catalog, 1);
    assert_eq!(report.matched_on_disk, 2);
    plan.apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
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

fn photo_id(
    library: &Library,
    fixture: &synthetic::Fixture,
    file: &str,
) -> catalog_sqlite::PhotoId {
    library
        .photo_states(&[fixture.root.join(file)])
        .expect("states")
        .remove(0)
        .expect("known")
        .0
}

fn assign(library: &mut Library, photo: &catalog_sqlite::PhotoId, names: &[&str]) {
    let targets: Vec<KeywordTarget> = names
        .iter()
        .map(|name| KeywordTarget::Path(vec![(*name).to_owned()]))
        .collect();
    library
        .assign_keywords(std::slice::from_ref(photo), &targets, &[])
        .expect("assign");
}

#[test]
fn flat_keywords_are_tidied_into_lightroom_paths_and_others_follow_the_policy() {
    let workspace = Workspace::new("tidy");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = library_with_our_values(&workspace, &fixture);
    let harbour = photo_id(&library, &fixture, "2024/harbour.raf");
    let beach = photo_id(&library, &fixture, "2024/beach.raf");
    // What a file written by Lightroom gives: every level a flat keyword.
    assign(
        &mut library,
        &harbour,
        &["Places", "Denmark", "Copenhagen", "Holiday"],
    );
    assign(&mut library, &beach, &["Sea"]);
    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");

    let fill = plan.report(Policy::FillEmpty, false);
    assert_eq!(field(&fill, Field::Keywords), (2, 1, 1), "beach conflicts");
    let take = plan.report(Policy::TakeLightroom, false);
    assert_eq!(field(&take, Field::Keywords), (2, 1, 2));

    let applied = plan
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
    assert_eq!(
        keyword_paths(&library, &fixture, "2024/harbour.raf"),
        vec![
            "Holiday",
            "Places › Denmark › Copenhagen",
            "Places › Mouritz/Hørslev"
        ]
    );
    assert_eq!(
        keyword_paths(&library, &fixture, "2024/beach.raf"),
        vec!["Sea"]
    );
    let tree = library.keyword_tree().expect("tree");
    assert!(tree.find_path(&["Denmark"]).is_none(), "flat copy deleted");
    assert!(
        tree.find_path(&["Copenhagen"]).is_none(),
        "flat copy deleted"
    );
    assert!(
        tree.find_path(&["Places"]).is_some(),
        "reused as the parent"
    );
    assert_eq!(applied.outcome.tree.counts().keywords_deleted, 2);

    // Undo puts the flat keywords back.
    let before: Vec<_> = applied
        .outcome
        .changes
        .iter()
        .map(|change| (change.id.clone(), change.before.clone()))
        .collect();
    library
        .restore_lightroom_import(
            applied.outcome.import,
            true,
            &before,
            &applied.outcome.tree,
            &applied.outcome.develop,
        )
        .expect("undo");
    assert_eq!(
        keyword_paths(&library, &fixture, "2024/harbour.raf"),
        vec!["Copenhagen", "Denmark", "Holiday", "Places"]
    );

    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    plan.apply(Policy::TakeLightroom, false, &mut library)
        .expect("take");
    assert_eq!(
        keyword_paths(&library, &fixture, "2024/beach.raf"),
        vec!["Holiday"]
    );
    assert!(
        library
            .keyword_tree()
            .expect("tree")
            .find_path(&["Sea"])
            .is_some(),
        "kept, only unassigned"
    );
}

#[test]
fn reimporting_finds_its_keywords_and_collections_again() {
    let workspace = Workspace::new("again");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = workspace.library();
    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    plan.apply(Policy::FillEmpty, true, &mut library)
        .expect("first");
    let keywords = library.keyword_tree().expect("tree").len();
    let collections = library.collections().expect("collections").len();
    assert_eq!(keywords, 8);
    // Renamed here since: still found through lightroom_items.
    let empty = library
        .collections()
        .expect("collections")
        .into_iter()
        .find(|collection| collection.name == "Empty")
        .expect("empty");
    library
        .rename_collection(empty.id, "Nothing yet")
        .expect("rename");

    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    let report = plan.report(Policy::FillEmpty, true);
    assert_eq!(report.tree.placement.keywords_created, 0);
    assert_eq!(report.tree.placement.collections_created, 0);
    assert_eq!(report.tree.placement.sets_created, 0);
    assert_eq!(report.tree.placement.memberships_added, 0);
    let second = plan
        .apply(Policy::FillEmpty, true, &mut library)
        .expect("second");
    assert_eq!(second.outcome.tree.counts().collections_created, 0);
    assert_eq!(library.keyword_tree().expect("tree").len(), keywords);
    assert_eq!(
        library.collections().expect("collections").len(),
        collections
    );
}

#[test]
fn reimport_keeps_a_master_represented_by_another_local_version() {
    let workspace = Workspace::new("master collection replacement");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = workspace.library();
    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    plan.apply(Policy::FillEmpty, false, &mut library)
        .expect("first import");
    let harbour = photo_id(&library, &fixture, "2024/harbour.raf");
    let versions = library.versions(&harbour).expect("versions");
    let [original, copy] = versions.as_slice() else {
        panic!("{versions:?}")
    };
    let local = library
        .create_version(&original.id, Some("B&W"))
        .expect("local version")
        .version;
    let collection = library
        .collections()
        .expect("collections")
        .into_iter()
        .find(|collection| collection.name == "Copenhagen")
        .expect("collection")
        .id;
    for (keep_local, keep_copy, added) in [(true, true, 0), (true, false, 1), (false, true, 1)] {
        library
            .remove_from_collection(collection, std::slice::from_ref(&harbour))
            .expect("remove original memberships");
        let members: Vec<_> = [(keep_local, &local.id), (keep_copy, &copy.id)]
            .into_iter()
            .filter(|(keep, _)| *keep)
            .map(|(_, version)| catalog_sqlite::Membership {
                photo: harbour.clone(),
                version: version.clone(),
                added_unix_ms: 0,
            })
            .collect();
        library
            .restore_memberships(collection, &members)
            .expect("replacement memberships");

        let plan =
            Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
        assert_eq!(
            plan.report(Policy::FillEmpty, false)
                .tree
                .placement
                .memberships_added,
            added,
            "preview with local={keep_local}, copy={keep_copy}"
        );
        let applied = plan
            .apply(Policy::FillEmpty, false, &mut library)
            .expect("reimport");
        assert_eq!(applied.outcome.tree.counts().memberships_added, added);

        let connection =
            rusqlite::Connection::open(workspace.0.join("archive.sqlite3")).expect("catalog");
        let mut query = connection
            .prepare(
                "SELECT m.version_id FROM collection_photos m
                 JOIN versions v ON v.id = m.version_id
                 WHERE m.collection_id = ?1 AND v.photo_id = ?2 ORDER BY m.version_id",
            )
            .expect("members");
        let actual: Vec<String> = query
            .query_map(
                rusqlite::params![collection.value(), harbour.as_str()],
                |row| row.get(0),
            )
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("ids");
        let mut expected = vec![
            if keep_local { &local.id } else { &original.id }.as_str(),
            copy.id.as_str(),
        ];
        expected.sort_unstable();
        assert_eq!(actual, expected);
    }
}

#[test]
fn reimport_preserves_a_copy_renamed_here_and_reports_its_lightroom_name() {
    let workspace = Workspace::new("local copy name");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = workspace.library();
    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    plan.apply(Policy::FillEmpty, false, &mut library)
        .expect("first import");
    let harbour = photo_id(&library, &fixture, "2024/harbour.raf");
    let copy = library.versions(&harbour).expect("versions")[1].id.clone();
    library.rename_version(&copy, "B&W").expect("rename here");
    for name in ["Copy 1", "Square"] {
        let connection = rusqlite::Connection::open(&fixture.catalog).expect("Lightroom");
        connection
            .execute(
                "UPDATE Adobe_images SET copyName = ?1 WHERE id_local = 6",
                [name],
            )
            .expect("Lightroom copy name");
        drop(connection);
        let plan =
            Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
        let report = plan.report(Policy::FillEmpty, false);
        assert!(
            report.copies[0]
                .differences
                .contains(&format!("Name in Lightroom: {name}; kept here: B&W"))
        );
        let applied = plan
            .apply(Policy::FillEmpty, false, &mut library)
            .expect("reimport");
        assert_eq!(library.versions(&harbour).expect("versions").len(), 2);
        assert_eq!(
            library.version(&copy).expect("copy").expect("present").name,
            "B&W"
        );
        for undo in [true, false] {
            library
                .restore_lightroom_import(
                    applied.outcome.import,
                    undo,
                    &[],
                    &applied.outcome.tree,
                    &applied.outcome.develop,
                )
                .expect("restore reimport");
            assert_eq!(
                library.version(&copy).expect("copy").expect("present").name,
                "B&W"
            );
        }
    }
}

/// The import may have numbered or normalised a copy's name; an unchanged
/// Lightroom name is not reported as a difference.
#[test]
fn reimport_accepts_the_name_the_import_gave_a_copy() {
    let workspace = Workspace::new("numbered copy name");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = workspace.library();
    let plan = Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    plan.apply(Policy::FillEmpty, false, &mut library)
        .expect("first import");
    let harbour = photo_id(&library, &fixture, "2024/harbour.raf");
    let copy = library.versions(&harbour).expect("versions")[1].id.clone();
    // As if a version here already had the name at the first import.
    library
        .rename_version(&copy, "Copy 1 (2)")
        .expect("numbered");
    let name_lines = |library: &Library| -> Vec<String> {
        let plan =
            Plan::new(Catalog::read(&fixture.catalog).expect("read"), library).expect("plan");
        plan.report(Policy::FillEmpty, false).copies[0]
            .differences
            .iter()
            .filter(|line| line.starts_with("Name in Lightroom"))
            .cloned()
            .collect()
    };
    assert!(name_lines(&library).is_empty());
    // Lightroom's decomposed "Café" is stored composed (NFC).
    let connection = rusqlite::Connection::open(&fixture.catalog).expect("Lightroom");
    connection
        .execute(
            "UPDATE Adobe_images SET copyName = ?1 WHERE id_local = 6",
            ["Cafe\u{301}"],
        )
        .expect("Lightroom copy name");
    drop(connection);
    library
        .rename_version(&copy, "Caf\u{e9}")
        .expect("composed");
    assert!(name_lines(&library).is_empty());
    library
        .rename_version(&copy, "Caf\u{e9} (1)")
        .expect("not ours");
    assert_eq!(
        name_lines(&library),
        ["Name in Lightroom: Cafe\u{301}; kept here: Caf\u{e9} (1)"]
    );
}

/// Stores links in the first imports' form, as an import before #228
/// step 4 left them, with flat keywords.
fn legacy_import(library: &mut Library, fixture: &synthetic::Fixture, catalog_path: &Path) {
    let harbour = photo_id(library, fixture, "2024/harbour.raf");
    let beach = photo_id(library, fixture, "2024/beach.raf");
    assign(library, &harbour, &["Copenhagen", "Holiday", "Places"]);
    let connection =
        rusqlite::Connection::open(fixture.root.parent().expect("dir").join("archive.sqlite3"))
            .expect("raw");
    connection
        .execute(
            "INSERT INTO lightroom_imports (id, catalog_path, policy, summary_json, imported_unix_ms)
             VALUES (1, ?1, 'fill-empty', '{}', 1)",
            [catalog_path.to_str().expect("utf-8")],
        )
        .expect("import");
    for (photo, image, keywords, collections) in [
        (
            &harbour,
            1,
            r#"["Places|Denmark|Copenhagen","Holiday"]"#,
            r#"["Quick Collection","Trips/Copenhagen"]"#,
        ),
        (&beach, 2, r#"["Holiday"]"#, r#"["Trips/Archive/S/H"]"#),
    ] {
        connection
            .execute(
                "INSERT INTO lightroom_links (photo_id, catalog_path, import_id, image_id,
                     image_uuid, lightroom_path, keyword_paths_json, collections_json)
                 VALUES (?1, ?2, 1, ?3, 'uuid', 'path', ?4, ?5)",
                rusqlite::params![
                    photo.as_str(),
                    catalog_path.to_str().expect("utf-8"),
                    image,
                    keywords,
                    collections
                ],
            )
            .expect("link");
    }
}

#[test]
fn cancelling_a_backfill_mid_transaction_rolls_back_its_keyword_tree() {
    use lightroom_import::{ReadObserver, ReadProgress};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    let workspace = Workspace::new("backfill-cancel");
    let fixture = synthetic::create(&workspace.0).unwrap();
    let mut library = library_with_our_values(&workspace, &fixture);
    legacy_import(&mut library, &fixture, &fixture.catalog);
    let backfill = Backfill::plan(&library).unwrap();
    let before = format!("{:?}", library.legacy_lightroom_links().unwrap());
    let counts = library.keyword_tree().unwrap();
    let cancel = AtomicBool::new(false);
    let report = |update: ReadProgress| {
        if update.step == "Checking the linked photos in this archive" {
            if update.done == 0 {
                std::thread::sleep(Duration::from_millis(110));
            } else {
                cancel.store(true, Ordering::Relaxed);
            }
        }
    };
    // Applying, so the cancelled run has written the keyword tree before it
    // stops at the first photo, ahead of any link; the transaction must take
    // the tree back. The links check only shows they stay untouched.
    let result = backfill.run_observed(&mut library, true, &ReadObserver::new(&cancel, &report));
    assert!(
        matches!(result, Err(catalog_sqlite::CatalogError::Io(error))
        if error.kind() == std::io::ErrorKind::Interrupted)
    );
    assert!(cancel.load(Ordering::Relaxed));
    assert_eq!(
        before,
        format!("{:?}", library.legacy_lightroom_links().unwrap())
    );
    assert_eq!(
        counts.keywords(),
        library.keyword_tree().unwrap().keywords()
    );

    // The same run left to finish does change both.
    backfill.run(&mut library, true).unwrap();
    assert_ne!(
        before,
        format!("{:?}", library.legacy_lightroom_links().unwrap())
    );
    assert_ne!(
        counts.keywords(),
        library.keyword_tree().unwrap().keywords()
    );
}

#[test]
fn the_backfill_applies_stored_paths_with_the_catalog_to_tell_names_from_nesting() {
    let workspace = Workspace::new("backfill");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = library_with_our_values(&workspace, &fixture);
    legacy_import(&mut library, &fixture, &fixture.catalog);
    let before = fs::read(&fixture.catalog).expect("lrcat");

    let backfill = Backfill::plan(&library).expect("plan");
    assert_eq!(backfill.sources.len(), 1);
    assert!(backfill.sources[0].read);
    assert!(
        backfill.sources[0].split.is_empty(),
        "{:?}",
        backfill.sources[0].split
    );
    let dry = backfill.run(&mut library, false).expect("dry run");
    assert_eq!(dry.report.photos, 2);
    assert_eq!(dry.report.not_readded, 1, "beach's Holiday was removed");
    assert_eq!(dry.report.counts.memberships_added, 3);
    assert_eq!(
        dry.report.counts.collections_created, 3,
        "Copenhagen, S/H, Quick"
    );
    assert_eq!(
        keyword_paths(&library, &fixture, "2024/harbour.raf"),
        vec!["Copenhagen", "Holiday", "Places"],
        "the dry run changes nothing"
    );

    let run = backfill.run(&mut library, true).expect("backfill");
    assert_eq!(run.report.photos_changed, 2);
    assert_eq!(
        keyword_paths(&library, &fixture, "2024/harbour.raf"),
        vec!["Holiday", "Places › Denmark › Copenhagen"]
    );
    assert!(keyword_paths(&library, &fixture, "2024/beach.raf").is_empty());
    let collections = library.collections().expect("collections");
    let named = |name: &str| {
        collections
            .iter()
            .find(|collection| collection.name == name)
    };
    assert_eq!(named("S/H").expect("S/H").photos, 1);
    assert_eq!(
        named("Quick Collection (Lightroom)").expect("quick").photos,
        1
    );
    assert!(named("Empty").is_none(), "not stored, not created");
    let keywords = library.keyword_tree().expect("tree");
    let copenhagen = keywords
        .find_path(&["Places", "Denmark", "Copenhagen"])
        .expect("path");
    assert_eq!(
        keywords.get(copenhagen).expect("keyword").synonyms,
        vec!["København"]
    );
    assert_eq!(
        fs::read(&fixture.catalog).expect("lrcat"),
        before,
        "untouched"
    );

    // Done: nothing left to backfill.
    assert!(Backfill::plan(&library).expect("again").is_empty());
    library
        .restore_lightroom_backfill(&run.change, true)
        .expect("undo");
    assert_eq!(
        keyword_paths(&library, &fixture, "2024/harbour.raf"),
        vec!["Copenhagen", "Holiday", "Places"]
    );
    assert_eq!(Backfill::plan(&library).expect("undone").sources.len(), 1);
}

#[test]
fn without_the_catalog_the_backfill_splits_and_lists_the_paths() {
    let workspace = Workspace::new("backfill-split");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = library_with_our_values(&workspace, &fixture);
    legacy_import(&mut library, &fixture, &workspace.0.join("Gone.lrcat"));
    let backfill = Backfill::plan(&library).expect("plan");
    let source = &backfill.sources[0];
    assert!(!source.read);
    assert_eq!(source.problem, None);
    assert_eq!(
        source.split,
        vec!["Trips › Archive › S › H", "Trips › Copenhagen"]
    );
    // Each path counts once, however many photos store it.
    assert_eq!(source.split_total, 2);
    backfill.run(&mut library, true).expect("backfill");
    assert_eq!(
        keyword_paths(&library, &fixture, "2024/harbour.raf"),
        vec!["Holiday", "Places › Denmark › Copenhagen"]
    );
    let collections = library.collections().expect("collections");
    assert!(collections.iter().any(|collection| collection.name == "H"));
    assert!(Backfill::plan(&library).expect("again").is_empty());
}
