//! "Import develop settings" (#319) on the synthetic catalog: the dry run's
//! counts, the policy for photos edited here, what is carried and what is
//! never carried, the per-photo report and the one undo step.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use catalog_sqlite::{
    DEVELOP_IMPORT_LABEL, EditCatalog, FileIdentity, Library, PhotoId, ScanOutcome, SourceFile,
};
use develop_settings::{Adjustments, MaskShape, WhiteBalanceMode};
use library_index::ThumbnailStore;
use lightroom_import::{
    Catalog, DeltaETask, DevelopPolicy, DevelopSection, PhotoReport, Plan, Policy, synthetic,
};

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "lightroom develop {name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical"))
    }

    fn catalog(&self) -> PathBuf {
        self.0.join("archive.sqlite3")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const AI_MASKS: &str = "AI masks (never carried: no AI)";

/// The synthetic catalog, and this catalog with its harbour and beach
/// photos; the harbour photo edited here when `edit_harbour`.
fn setup(name: &str, edit_harbour: bool) -> (Workspace, synthetic::Fixture, Library, [PhotoId; 2]) {
    let workspace = Workspace::new(name);
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let mut library = Library::open(&workspace.catalog()).expect("library");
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
    let ids: Vec<PhotoId> = library
        .register(scan, &files)
        .expect("register")
        .into_iter()
        .map(|registered| registered.photo.id)
        .collect();
    library
        .finish_scan(scan, ScanOutcome::Completed)
        .expect("finish");
    if edit_harbour {
        let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
        let mut document = edits.load(&ids[0]).expect("load");
        let mut mine = document.committed().adjustments.clone();
        mine.light.exposure_ev = 0.7;
        assert!(document.apply_adjustments(mine, "Exposure"));
        edits.save(&ids[0], &document).expect("save");
    }
    let ids = [ids[0].clone(), ids[1].clone()];
    (workspace, fixture, library, ids)
}

fn adjustments(workspace: &Workspace, photo: &PhotoId) -> Adjustments {
    EditCatalog::open(&workspace.catalog())
        .expect("edits")
        .load(photo)
        .expect("load")
        .committed()
        .adjustments
        .clone()
}

fn scanned_plan(fixture: &synthetic::Fixture, library: &Library) -> Plan {
    let mut plan =
        Plan::new(Catalog::read(&fixture.catalog).expect("read"), library).expect("plan");
    plan.develop = Some(plan.scan_develop().expect("scan"));
    plan
}

/// The quarter turns imported for an original with Exif `orientation`
/// that Lightroom shows with orientation `code`.
fn imported_turns(name: &str, orientation: u16, code: &str) -> u8 {
    let workspace = Workspace::new(name);
    let fixture = synthetic::create(&workspace.0).unwrap();
    let path = fixture.root.join("2024/harbour.raf");
    fs::write(
        &path,
        raw_loader::samples::rotated_film_scan_nef("Nikon", "Scan", 4, 3, orientation),
    )
    .unwrap();
    // The bounded reader maps values as inspection, which it replaced, does.
    assert_eq!(
        raw_loader::read_file_orientation(&path).map(u16::from),
        Some(raw_loader::ExifOrientation::from_exif(orientation).exif_value()),
        "Exif orientation {orientation}"
    );
    rusqlite::Connection::open(&fixture.catalog)
        .unwrap()
        .execute(
            "UPDATE Adobe_images SET orientation = ?1 WHERE id_local = 1",
            [code],
        )
        .unwrap();
    let mut library = Library::open(&workspace.catalog()).unwrap();
    let plan = scanned_plan(&fixture, &library);
    let applied = plan
        .apply_with(
            Policy::FillEmpty,
            false,
            Some(DevelopPolicy::Unedited),
            &mut library,
        )
        .unwrap();
    let photo = applied
        .outcome
        .linked
        .iter()
        .find(|id| library.photo(id).unwrap().unwrap().path == path)
        .unwrap();
    adjustments(&workspace, photo).geometry.quarter_turns
}

#[test]
fn upright_lightroom_orientation_can_be_a_user_turn_back_from_a_sideways_original() {
    assert_eq!(imported_turns("turn-back", 6, "AB"), 3);
}

#[test]
fn an_invalid_exif_orientation_imports_lightroom_turns_from_upright() {
    // Inspection reads Exif orientation 0 as upright; the import must turn
    // the photo as it would an upright original, not drop Lightroom's turn.
    let upright = imported_turns("upright", 1, "BC");
    assert_ne!(upright, 0);
    assert_eq!(imported_turns("invalid", 0, "BC"), upright);
    assert_eq!(imported_turns("unknown", 9, "BC"), upright);
}

fn section(plan: &Plan, policy: DevelopPolicy) -> DevelopSection {
    plan.report_with(Policy::FillEmpty, false, Some(policy))
        .develop
        .expect("develop section")
}

#[test]
fn the_dry_run_counts_what_each_policy_brings() {
    let (_workspace, fixture, library, _) = setup("dry", true);
    let mut plan =
        Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    assert_eq!(plan.report(Policy::FillEmpty, false).develop, None);
    let unscanned = section(&plan, DevelopPolicy::Unedited);
    assert!(!unscanned.scanned);
    assert_eq!(unscanned.will_import, 0);

    plan.develop = Some(plan.scan_develop().expect("scan"));
    let scan = plan.develop.as_ref().expect("scan");
    // Harbour, its virtual copy, beach and forest.
    assert_eq!(scan.images.len(), 4);

    let unedited = section(&plan, DevelopPolicy::Unedited);
    assert!(unedited.scanned);
    assert_eq!(unedited.with_settings, 3, "harbour, its copy and beach");
    assert_eq!(unedited.at_defaults, 1, "forest");
    assert_eq!(unedited.kept_edited, 1, "harbour is edited here");
    assert_eq!(unedited.will_import, 2);
    assert_eq!(unedited.not_carried, [(AI_MASKS.to_owned(), 1)]);
    assert_eq!((unedited.crops, unedited.masks, unedited.spots), (1, 0, 0));

    let overwrite = section(&plan, DevelopPolicy::Overwrite);
    assert_eq!(overwrite.kept_edited, 0);
    assert_eq!(overwrite.overwritten, 1);
    assert_eq!(overwrite.will_import, 3);
    assert_eq!(overwrite.crops, 2);
    assert_eq!((overwrite.with_masks, overwrite.masks), (1, 1));
    assert_eq!((overwrite.with_spots, overwrite.spots), (1, 2));
    assert_eq!(overwrite.not_carried, [(AI_MASKS.to_owned(), 1)]);
    // Per field: in how many of the two photos it is mapped, approximated
    // or skipped.
    let field = |name: &str| {
        overwrite
            .fields
            .iter()
            .find(|count| count.field == name)
            .map(|count| (count.mapped, count.approximated, count.skipped))
    };
    assert_eq!(
        field("Exposure2012"),
        Some((0, 2, 0)),
        "{:#?}",
        overwrite.fields
    );
    assert_eq!(field("CropLeft"), Some((2, 0, 0)));
    assert_eq!(
        field("LuminanceSmoothing"),
        Some((0, 1, 0)),
        "approximated (#321)"
    );
    assert_eq!(
        field("MaskGroupBasedCorrections"),
        Some((0, 0, 1)),
        "the beach's AI mask"
    );
    assert_eq!(
        field("CircularGradientBasedCorrections"),
        Some((0, 1, 0)),
        "the harbour's radial"
    );
}

#[test]
fn unedited_photos_take_lightroom_s_settings_and_edited_ones_keep_theirs() {
    let (workspace, fixture, mut library, [harbour, beach]) = setup("unedited", true);
    let plan = scanned_plan(&fixture, &library);
    let applied = plan
        .apply_with(
            Policy::FillEmpty,
            false,
            Some(DevelopPolicy::Unedited),
            &mut library,
        )
        .expect("apply");
    assert_eq!(applied.outcome.develop.len(), 2);
    assert!(
        applied
            .outcome
            .develop
            .iter()
            .any(|member| member.photo == beach)
    );
    let copy = library
        .versions(&harbour)
        .expect("versions")
        .pop()
        .expect("copy");
    assert_eq!(copy.name, "Copy 1");
    let copied = EditCatalog::open(&workspace.catalog())
        .expect("edits")
        .load_version(&copy.id)
        .expect("load copy");
    assert!(copied.committed().adjustments.geometry.crop.is_some());
    assert_eq!(adjustments(&workspace, &harbour).light.exposure_ev, 0.7);
    assert!(
        library
            .lightroom_develop_report(&harbour)
            .expect("report")
            .is_none()
    );

    let beach_now = adjustments(&workspace, &beach);
    assert!((beach_now.light.exposure_ev + 0.2).abs() < 1e-6);
    assert!(beach_now.masks.is_empty(), "the AI mask is never carried");
    let stored = library
        .lightroom_develop_report(&beach)
        .expect("report")
        .expect("stored");
    assert_eq!(stored.import, applied.outcome.import);
    assert_eq!(stored.delta_e, None);
    let report = PhotoReport::parse(&stored.report_json).expect("parse");
    assert_eq!(report.lightroom_image, 2);
    assert_eq!(report.not_carried, [AI_MASKS]);
    assert!(report.rows.iter().any(|(field, value, outcome, _)| {
        field.starts_with("MaskGroupBasedCorrections 1")
            && value.contains("Subject")
            && outcome == "skipped"
    }));

    let summary: serde_json::Value = serde_json::from_str(
        &library.lightroom_imports().expect("imports")[0]
            .import
            .summary_json,
    )
    .expect("summary");
    assert_eq!(summary["develop"]["policy"], "unedited");
    assert_eq!(summary["develop"]["imported"], 2);
    assert_eq!(summary["develop"]["kept_edited"], 1);
}

#[test]
fn overwrite_carries_the_crop_masks_and_spots_in_one_undo_step() {
    let (workspace, fixture, mut library, [harbour, beach]) = setup("overwrite", true);
    let plan = scanned_plan(&fixture, &library);
    let applied = plan
        .apply_with(
            Policy::FillEmpty,
            false,
            Some(DevelopPolicy::Overwrite),
            &mut library,
        )
        .expect("apply");
    assert_eq!(applied.outcome.develop.len(), 3);
    let copy = library
        .versions(&harbour)
        .expect("versions")
        .pop()
        .expect("copy");

    let carried = adjustments(&workspace, &harbour);
    let crop = carried.geometry.crop.expect("crop");
    assert!(
        (crop.x - 0.05).abs() < 1e-4 && (crop.width - 0.9).abs() < 1e-4,
        "{crop:?}"
    );
    assert!(
        (crop.y - 0.1).abs() < 1e-4 && (crop.height - 0.8).abs() < 1e-4,
        "{crop:?}"
    );
    assert!(!carried.geometry.profile_corrections);
    assert_eq!(carried.white_balance.mode, WhiteBalanceMode::Custom);
    assert!((carried.light.exposure_ev - 0.35).abs() < 1e-6);
    let [mask] = carried.masks.as_slice() else {
        panic!("one mask: {:?}", carried.masks);
    };
    assert_eq!(mask.name, "Glow");
    assert!(matches!(mask.shape, MaskShape::Radial { .. }));
    assert_eq!(carried.spots.len(), 2);
    let report = PhotoReport::parse(
        &library
            .lightroom_develop_report(&harbour)
            .expect("report")
            .expect("stored")
            .report_json,
    )
    .expect("parse");
    assert_eq!(
        report.carried,
        [
            "crop",
            "lens corrections off",
            "white balance",
            "1 mask",
            "2 spots",
            "3 other settings"
        ]
    );
    assert!(report.not_carried.is_empty(), "{:?}", report.not_carried);
    let history: Vec<String> = EditCatalog::open(&workspace.catalog())
        .expect("edits")
        .load(&harbour)
        .expect("load")
        .history()
        .entries()
        .map(|entry| entry.label.clone())
        .collect();
    assert_eq!(history, ["Exposure", DEVELOP_IMPORT_LABEL]);

    // Undo restores both photos' own settings and drops the reports.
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
    assert_eq!(adjustments(&workspace, &harbour).light.exposure_ev, 0.7);
    assert!(adjustments(&workspace, &harbour).masks.is_empty());
    assert_eq!(adjustments(&workspace, &beach), Adjustments::default());
    assert!(library.version(&copy.id).expect("version").is_none());
    assert!(
        library
            .lightroom_develop_report(&harbour)
            .expect("report")
            .is_none()
    );

    // Redo brings them back.
    let after: Vec<_> = applied
        .outcome
        .changes
        .iter()
        .map(|change| (change.id.clone(), change.after.clone()))
        .collect();
    library
        .restore_lightroom_import(
            applied.outcome.import,
            false,
            &after,
            &applied.outcome.tree,
            &applied.outcome.develop,
        )
        .expect("redo");
    assert_eq!(adjustments(&workspace, &harbour), carried);
    assert_eq!(library.version(&copy.id).expect("version"), Some(copy));
    assert!(
        library
            .lightroom_develop_report(&harbour)
            .expect("report")
            .is_some()
    );
}

#[test]
fn reimport_updates_the_copy_without_overwriting_it_with_the_master() {
    let (workspace, fixture, mut library, [harbour, _]) = setup("copy reimport", false);
    let plan = scanned_plan(&fixture, &library);
    plan.apply_with(
        Policy::FillEmpty,
        false,
        Some(DevelopPolicy::Unedited),
        &mut library,
    )
    .expect("first import");
    let versions = library.versions(&harbour).expect("versions");
    let [original, copy] = versions.as_slice() else {
        panic!("{versions:?}")
    };
    assert!(original.current && !copy.current);
    let edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let master_settings = edits
        .load_version(&original.id)
        .expect("master")
        .committed()
        .clone();
    let copy_settings = edits
        .load_version(&copy.id)
        .expect("copy")
        .committed()
        .clone();

    let lr = rusqlite::Connection::open(&fixture.catalog).expect("Lightroom");
    lr.execute(
        "UPDATE Adobe_images SET copyName = 'Square' WHERE id_local = 6",
        [],
    )
    .expect("rename Lightroom copy");
    drop(lr);
    synthetic::add_develop(
        &fixture.catalog,
        6,
        r#"s = { ProcessVersion = "11.0", Exposure2012 = 1.25 }"#,
        true,
        None,
    )
    .expect("edit Lightroom copy");
    library.make_current(&copy.id).expect("make copy current");
    drop(library);
    let mut library = Library::open(&workspace.catalog()).expect("reopen");
    let plan = scanned_plan(&fixture, &library);
    assert_eq!(section(&plan, DevelopPolicy::Unedited).will_import, 0);
    assert!(
        plan.report(Policy::TakeLightroom, false).copies[0]
            .differences
            .contains(&"Name in Lightroom: Square; kept here: Copy 1".to_owned())
    );
    let applied = plan
        .apply_with(
            Policy::TakeLightroom,
            false,
            Some(DevelopPolicy::Overwrite),
            &mut library,
        )
        .expect("reimport");
    let versions = library.versions(&harbour).expect("versions");
    let [original_after, copy_after] = versions.as_slice() else {
        panic!("{versions:?}")
    };
    assert_eq!(original_after.id, original.id);
    assert_eq!(copy_after.id, copy.id);
    assert!(copy_after.current);
    assert_eq!(copy_after.name, "Copy 1");
    assert_eq!(
        edits
            .load_version(&original.id)
            .expect("master")
            .committed(),
        &master_settings
    );
    assert_eq!(
        edits
            .load_version(&copy.id)
            .expect("copy")
            .committed()
            .adjustments
            .light
            .exposure_ev,
        1.25
    );
    let report = library
        .lightroom_develop_report(&harbour)
        .expect("report")
        .expect("copy report");
    assert_eq!(
        PhotoReport::parse(&report.report_json)
            .expect("report")
            .lightroom_image,
        6
    );
    assert!(
        !library
            .lightroom_develop_is_current(&harbour, applied.outcome.import)
            .expect("measurement eligibility")
    );

    library
        .restore_lightroom_import(
            applied.outcome.import,
            true,
            &[],
            &applied.outcome.tree,
            &applied.outcome.develop,
        )
        .expect("undo update");
    assert_eq!(
        library
            .version(&copy.id)
            .expect("copy")
            .expect("present")
            .name,
        "Copy 1"
    );
    assert_eq!(
        edits.load_version(&copy.id).expect("copy").committed(),
        &copy_settings
    );
}

#[test]
fn without_the_option_no_develop_settings_are_imported() {
    let (workspace, fixture, mut library, [harbour, beach]) = setup("off", false);
    let plan = scanned_plan(&fixture, &library);
    let applied = plan
        .apply(Policy::FillEmpty, false, &mut library)
        .expect("apply");
    assert!(applied.outcome.develop.is_empty());
    for photo in [&harbour, &beach] {
        assert_eq!(adjustments(&workspace, photo), Adjustments::default());
        assert!(
            library
                .lightroom_develop_report(photo)
                .expect("report")
                .is_none()
        );
    }
    let summary: serde_json::Value = serde_json::from_str(
        &library.lightroom_imports().expect("imports")[0]
            .import
            .summary_json,
    )
    .expect("summary");
    assert!(summary["develop"].is_null());
}

#[test]
fn the_background_measurement_finishes_and_says_why_it_could_not_measure() {
    let (workspace, fixture, mut library, [_, beach]) = setup("delta", false);
    let plan = scanned_plan(&fixture, &library);
    plan.apply_with(
        Policy::FillEmpty,
        false,
        Some(DevelopPolicy::Unedited),
        &mut library,
    )
    .expect("apply");
    let mut task = DeltaETask::start(
        workspace.catalog(),
        ThumbnailStore::new(&workspace.0.join("cache")),
        vec![beach.clone()],
        None,
    );
    let started = std::time::Instant::now();
    while task.progress().busy {
        assert!(started.elapsed().as_secs() < 60, "{:?}", task.progress());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let progress = task.progress();
    // The synthetic originals are stubs: nothing to render.
    assert_eq!((progress.measured, progress.unmeasured), (0, 1));
    assert!(progress.last_error.is_some());
    assert_eq!(progress.mean(), None);
    assert!(task.try_measured().is_empty());
    task.shutdown();
    assert_eq!(
        library
            .lightroom_develop_report(&beach)
            .expect("report")
            .expect("imported")
            .delta_e,
        None
    );
}

/// Applies `change` to `photo`'s develop as one step of its history, here.
fn edit_here(workspace: &Workspace, photo: &PhotoId, change: impl FnOnce(&mut Adjustments)) {
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let mut document = edits.load(photo).expect("load");
    let mut adjustments = document.committed().adjustments.clone();
    change(&mut adjustments);
    assert!(document.apply_adjustments(adjustments, "Edit"));
    edits.save(photo, &document).expect("save");
}

#[test]
fn a_photo_edited_after_an_unmeasured_import_stays_unmeasured() {
    let (workspace, fixture, mut library, [harbour, beach]) = setup("edited since", true);
    let first = scanned_plan(&fixture, &library)
        .apply_with(
            Policy::FillEmpty,
            false,
            Some(DevelopPolicy::Unedited),
            &mut library,
        )
        .expect("first import")
        .outcome
        .import;
    assert_eq!(
        library.lightroom_develop_unmeasured().expect("unmeasured"),
        std::slice::from_ref(&beach)
    );

    // Beach is edited before it is measured, and harbour is back at the
    // defaults, so the second import brings harbour's settings only.
    edit_here(&workspace, &beach, |adjustments| {
        adjustments.light.exposure_ev = 1.5;
    });
    edit_here(&workspace, &harbour, |adjustments| {
        *adjustments = Adjustments::default();
    });
    assert!(
        !library
            .lightroom_develop_is_current(&beach, first)
            .expect("current")
    );
    let second = scanned_plan(&fixture, &library)
        .apply_with(
            Policy::FillEmpty,
            false,
            Some(DevelopPolicy::Unedited),
            &mut library,
        )
        .expect("second import")
        .outcome;
    assert_eq!(
        second
            .develop
            .iter()
            .map(|member| &member.photo)
            .collect::<Vec<_>>(),
        [&harbour]
    );
    assert_eq!(
        library.lightroom_develop_unmeasured().expect("unmeasured"),
        std::slice::from_ref(&harbour),
        "beach's develop is the edit now, not the import"
    );

    // Measuring it anyway stores nothing, before or after rendering.
    let edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let measured = lightroom_import::measure_develop_delta_e(
        &mut library,
        &edits,
        &ThumbnailStore::new(&workspace.0.join("cache")),
        &beach,
        &render_core::RenderControl::default(),
    )
    .expect("measure");
    assert!(
        measured
            .as_ref()
            .is_err_and(|why| why.contains("changed since the import")),
        "{measured:?}"
    );
    assert!(
        !library
            .set_lightroom_develop_delta_e(&beach, first, 2.0)
            .expect("set")
    );
    assert_eq!(
        library
            .lightroom_develop_report(&beach)
            .expect("report")
            .expect("imported")
            .delta_e,
        None
    );

    // Undoing the edit makes the import's settings the photo's again.
    let mut edits = EditCatalog::open(&workspace.catalog()).expect("edits");
    let mut document = edits.load(&beach).expect("load");
    assert!(document.undo());
    edits.save(&beach, &document).expect("save");
    assert!(
        library
            .lightroom_develop_is_current(&beach, first)
            .expect("current")
    );
    assert_eq!(
        library.lightroom_develop_unmeasured().expect("unmeasured"),
        [beach.clone(), harbour.clone()]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    );
    assert!(
        library
            .set_lightroom_develop_delta_e(&beach, first, 2.0)
            .expect("set")
    );
}
