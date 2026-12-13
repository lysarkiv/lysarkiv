//! Lightroom's root folders and the offline import on the real window,
//! catalog, Library and background task (#227 step 5): the dry run names
//! a root on a volume that is not connected and how many photos import as
//! offline; the import adds the roots to FOLDERS with that volume; the
//! offline photos get Lightroom's previews as thumbnails in the
//! background; and Choose… points a missing root at the volume. The
//! fixture's volume is a `/Volumes` path that is never mounted.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use lightroom_import::synthetic;
use serde_json::{Value, json};
use slint::{ComponentHandle, Model};

use super::{Harness, file_state, tree_state};
use crate::control::{inspect, widgets};
use crate::library::{self, LibraryController};
use crate::lightroom;
use crate::{LibraryState, LightroomRoot, LightroomState, install_library};

/// Drains until `done` holds.
fn wait_until(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&LibraryController) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if done(&library.borrow()) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn rows(library: &LibraryController) -> Vec<Value> {
    library.inspect_collections()["sidebar"]["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn row(library: &LibraryController, kind: &str, name: &str) -> Option<Value> {
    rows(library).into_iter().find(|row| {
        row["kind"].as_str().is_some_and(|k| k.starts_with(kind)) && row["name"] == name
    })
}

#[test]
fn lightroom_roots_on_a_volume_that_is_not_connected_import_as_offline() {
    let workspace =
        PathBuf::from("/tmp").join(format!("pwl227s5-lightroom-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let fixture = synthetic::create_offline(&workspace.join("lightroom")).expect("fixture");
    let volume_name = fixture
        .volume
        .file_name()
        .expect("volume name")
        .to_string_lossy()
        .into_owned();
    let untouched = file_state(&fixture.catalog);
    let previews = lightroom_import::previews_beside(&fixture.catalog);
    let previews_untouched = tree_state(&previews);

    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let controller = Rc::clone(&installed.lightroom);
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let wait = |ui: &mut Harness| {
        let applied = controller.borrow_mut().wait();
        lightroom::finish(&controller, &library, applied);
        ui.render();
    };
    let count = |label: &str| {
        state
            .get_counts()
            .iter()
            .find(|count| count.label == label)
            .map(|count| count.value.to_string())
            .unwrap_or_else(|| panic!("no {label}: {:?}", state.get_counts()))
    };
    let root_of = |recorded: &str| -> LightroomRoot {
        state
            .get_roots()
            .iter()
            .find(|root| root.recorded == recorded)
            .unwrap_or_else(|| panic!("no root {recorded}"))
    };
    let gone_recorded = fixture.gone_root.clone();

    // The dry run: the volume's root is offline, not an error.
    run(
        "lightroom.open",
        json!({"path": fixture.catalog.display().to_string()}),
    )
    .expect("open the catalog");
    wait(&mut ui);
    assert!(state.get_has_report(), "{}", state.get_problem());
    assert_eq!(state.get_import_label(), "Import 4 Photos");
    assert_eq!(count("Imported as offline"), "3");
    assert_eq!(count("Missing"), "1");
    let offline = root_of(&fixture.offline_root);
    assert!(offline.offline && !offline.found);
    assert_eq!(
        offline.status,
        format!("{volume_name}: not connected; 3 photos will be imported as offline").as_str()
    );
    assert!(!root_of(&gone_recorded).offline);
    assert!(
        state
            .get_notes()
            .iter()
            .any(|note| note.contains("Lightroom's previews as their thumbnails")),
        "{:?}",
        state.get_notes()
    );
    // No volume to offer yet: Choose… picks a folder.
    assert_eq!(state.get_root_choices().row_count(), 0);
    let report = inspect::lightroom(&state);
    let offline_index = offline.index;
    assert_eq!(report["roots"][offline_index as usize]["offline"], true);
    ui.snapshot("lightroom-offline-dry-run");

    // The import: the roots join FOLDERS, the volume is offline, and the
    // background task gives the photos Lightroom's previews.
    run("lightroom.import", Value::Null).expect("import");
    wait(&mut ui);
    let status = app.global::<LibraryState>().get_status_label().to_string();
    assert!(
        status.contains("4 added (3 offline)") && status.contains("2 new folders in FOLDERS"),
        "{status}"
    );
    wait_until(&mut ui, &library, "the volume's row", |library| {
        row(library, "volume", &volume_name).is_some()
            && row(library, "folder", "Archive").is_some()
    });
    let volume_row = row(&library.borrow(), "volume", &volume_name).expect("volume");
    assert_eq!(volume_row["count"], "3", "{volume_row}");
    assert!(row(&library.borrow(), "folder", "Offline Local").is_some());
    assert!(
        row(&library.borrow(), "folder", "Offline Gone").is_none(),
        "a missing root is skipped"
    );
    wait_until(&mut ui, &library, "Lightroom's thumbnails", |library| {
        library
            .lightroom_thumbnail_progress()
            .is_some_and(|progress| progress.made >= 2 && !progress.busy)
    });
    let progress = library
        .borrow()
        .lightroom_thumbnail_progress()
        .expect("progress");
    assert_eq!((progress.made, progress.failed), (2, 0), "{progress:?}");
    assert_eq!(
        inspect::lightroom_thumbnails(Some(progress))["made"],
        json!(2)
    );
    let archive = row(&library.borrow(), "folder", "Archive").expect("Archive");
    let key = archive["key"].as_str().expect("key").to_owned();
    super::click_id(&mut ui, &format!("sidebar.{key}"));
    // Two of the three have a preview in Lightroom.
    wait_until(&mut ui, &library, "the thumbnails in the grid", |_| {
        let tiles = app.global::<LibraryState>().get_tiles();
        let shown = tiles.iter().filter(|tile| tile.shown).count();
        let images = tiles
            .iter()
            .filter(|tile| tile.shown && tile.has_image)
            .count();
        (shown, images) == (3, 2)
    });
    ui.snapshot("lightroom-offline-thumbnails");

    // Again: nothing new, and Choose… can point the gone root at the
    // volume that is not connected.
    run(
        "lightroom.open",
        json!({"path": fixture.catalog.display().to_string()}),
    )
    .expect("open again");
    wait(&mut ui);
    assert_eq!(
        root_of(&fixture.offline_root).status,
        format!("{volume_name}: not connected; 3 photos already in this catalog").as_str()
    );
    let choices: Vec<String> = state
        .get_root_choices()
        .iter()
        .map(|item| item.label.to_string())
        .collect();
    assert_eq!(
        choices,
        [
            "Folder…".to_owned(),
            format!("This root is on {volume_name}")
        ]
    );
    let gone = root_of(&gone_recorded).index;
    let choose = format!("lightroom.root.{gone}.choose");
    assert!(widgets::find(&ui.app, &choose).is_ok(), "{choose}");
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    let volume_id = inspect::lightroom(&state)["root_choices"][1]["id"]
        .as_str()
        .and_then(|id| id.strip_prefix("volume-"))
        .and_then(|id| id.parse::<i64>().ok())
        .expect("the volume's id");
    assert!(
        run("lightroom.remap", json!({"index": gone, "volume": 999_999})).is_err(),
        "only a volume that is not connected"
    );
    run(
        "lightroom.remap",
        json!({"index": gone, "volume": volume_id}),
    )
    .expect("remap");
    wait(&mut ui);
    let pinned = root_of(&gone_recorded);
    assert!(pinned.offline, "{:?}", pinned.status);
    assert_eq!(
        pinned.status,
        format!("{volume_name}: not connected; 1 photo will be imported as offline").as_str()
    );
    assert_eq!(count("Imported as offline"), "1");
    assert!(widgets::find(&ui.app, &format!("lightroom.root.{gone}.reset")).is_ok());
    ui.snapshot("lightroom-offline-choose-volume");
    // It fits a 13" screen.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for id in ["lightroom.dialog", "lightroom.import", choose.as_str()] {
        let (x, y, w, h) = widgets::find(&ui.app, id).expect(id).rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + w <= 1440.5 && y + h <= 891.5,
            "{id} at {x} {y} {w} {h}"
        );
    }
    ui.app.window().set_size(slint::LogicalSize::new(
        super::WIDTH as f32,
        super::HEIGHT as f32,
    ));
    run("lightroom.import", Value::Null).expect("import the pinned root");
    wait(&mut ui);
    wait_until(&mut ui, &library, "the pinned root's row", |library| {
        row(library, "folder", "Offline Gone").is_some()
    });
    let status = app.global::<LibraryState>().get_status_label().to_string();
    assert!(
        status.starts_with("Imported from Offline.lrcat: 5 photos linked")
            && status.contains("1 added (1 offline), 1 new folder in FOLDERS"),
        "{status}"
    );

    assert_eq!(file_state(&fixture.catalog), untouched);
    assert_eq!(tree_state(&previews), previews_untouched);
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Info panel's `label` row in its Lightroom section, if any.
fn lightroom_info(library: &RefCell<LibraryController>, label: &str) -> Option<String> {
    let report = library.borrow().info_report().expect("a current photo");
    report["sections"]
        .as_array()?
        .iter()
        .find(|section| section["title"] == library::info::LIGHTROOM)?["rows"]
        .as_array()?
        .iter()
        .find(|row| row["label"] == label)
        .and_then(|row| row["value"].as_str().map(str::to_owned))
}

/// "Import develop settings" (#319) on the real window, catalog and
/// renderer: the dry run's DEVELOP SETTINGS section under each policy,
/// the overwrite warning, the import in the same undo step, the per-photo
/// report in the Info panel and the background ΔE against Lightroom's
/// previews. The fixture's harbour has a crop, a radial mask and two
/// spots; its beach an AI Subject mask, which is never carried.
#[test]
fn lightroom_develop_settings_import_with_policy_report_and_undo() {
    use catalog_sqlite::{EditCatalog, PhotoId};

    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        PathBuf::from("/tmp").join(format!("pwl319-lightroom-develop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let fixture = synthetic::create(&workspace.join("lightroom")).expect("fixture");
    for (raw, original) in [
        ("fujifilm-x-pro2-iso500-compressed.raf", "2024/harbour.raf"),
        ("fujifilm-gfx-50r-iso100-compressed.raf", "2024/beach.raf"),
        ("pentax-k10d-iso100.pef", "2024/forest.pef"),
    ] {
        std::fs::copy(fixtures.join(raw), fixture.root.join(original)).expect("original");
    }
    let untouched = file_state(&fixture.catalog);

    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let controller = Rc::clone(&installed.lightroom);
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let wait = |ui: &mut Harness| {
        let applied = controller.borrow_mut().wait();
        lightroom::finish(&controller, &library, applied);
        ui.render();
    };
    let develop = |label: &str| -> Option<(String, String)> {
        state
            .get_develop()
            .iter()
            .find(|count| count.label == label)
            .map(|count| (count.value.to_string(), count.detail.to_string()))
    };
    let value = |label: &str| {
        develop(label)
            .unwrap_or_else(|| panic!("no {label}: {:?}", state.get_develop()))
            .0
    };

    library
        .borrow_mut()
        .open_folder(&fixture.root.join("2024"))
        .expect("open");
    super::browse::show_grid(&ui.app, &library);
    super::wait_for_grid(&mut ui, &library, 3);
    let id_of = |name: &str| -> PhotoId {
        library
            .borrow()
            .photos()
            .iter()
            .find(|photo| photo.file_name == name)
            .map(|photo| photo.id.clone())
            .unwrap_or_else(|| panic!("no {name}"))
    };
    let (harbour, beach) = (id_of("harbour.raf"), id_of("beach.raf"));
    let adjustments = |photo: &PhotoId| {
        EditCatalog::open(&catalog)
            .expect("edits")
            .load(photo)
            .expect("load")
            .committed()
            .adjustments
            .clone()
    };
    // Harbour is edited here: the default policy keeps its edit.
    {
        let mut edits = EditCatalog::open(&catalog).expect("edits");
        let mut document = edits.load(&harbour).expect("load");
        let mut mine = document.committed().adjustments.clone();
        mine.light.exposure_ev = 0.7;
        assert!(document.apply_adjustments(mine, "Exposure"));
        edits.save(&harbour, &document).expect("save");
    }

    // The dry run: off by default; ticking it reads the settings.
    run(
        "lightroom.open",
        json!({"path": fixture.catalog.display().to_string()}),
    )
    .expect("open the catalog");
    wait(&mut ui);
    assert!(state.get_has_report(), "{}", state.get_problem());
    assert!(!state.get_import_develop());
    assert!(widgets::find(&ui.app, "lightroom.develop").is_ok());
    assert!(widgets::find(&ui.app, "lightroom.develop.report").is_err());
    assert!(widgets::find(&ui.app, "lightroom.develop.policy").is_err());
    run("lightroom.develop", json!({"import": true})).expect("develop");
    assert!(state.get_import_develop());
    assert!(state.get_busy(), "the settings are read in the background");
    wait(&mut ui);
    assert!(!state.get_busy());
    assert_eq!(state.get_problem(), "");
    assert_eq!(value("With settings"), "2");
    assert_eq!(value("Edited here"), "1");
    assert_eq!(value("Will import"), "1");
    assert_eq!(value("At defaults"), "1", "forest");
    assert!(develop("Edits replaced").is_none());
    let (kinds, detail) = develop("Not carried").expect("not carried");
    assert_eq!(kinds, "1");
    assert!(
        detail.contains("AI masks (never carried: no AI)"),
        "{detail}"
    );
    assert!(!state.get_develop_warning());
    assert!(
        state.get_develop_note().contains("keep their edits"),
        "{}",
        state.get_develop_note()
    );
    let details = || -> Vec<String> {
        state
            .get_develop_details()
            .iter()
            .map(|detail| detail.to_string())
            .collect()
    };
    assert!(
        details().contains(&"Not carried: AI masks (never carried: no AI) — 1 photo".to_owned()),
        "{:#?}",
        details()
    );
    assert!(
        details().contains(&"MaskGroupBasedCorrections: 1 skipped".to_owned()),
        "{:#?}",
        details()
    );
    let report = inspect::lightroom(&state);
    assert_eq!(report["develop"]["import"], true);
    assert_eq!(report["develop"]["policy"], 0);
    // Tall enough to show the whole report (laid out, not rendered).
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 2400.0));
    state.set_develop_details_open(true);
    for id in [
        "lightroom.develop",
        "lightroom.develop.policy",
        "lightroom.develop.note",
        "lightroom.develop.report",
        "lightroom.develop.details",
        "lightroom.develop.details.list",
    ] {
        assert!(widgets::find(&ui.app, id).is_ok(), "{id} is missing");
    }
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    state.set_develop_details_open(false);
    ui.app.window().set_size(slint::LogicalSize::new(
        super::WIDTH as f32,
        super::HEIGHT as f32,
    ));
    ui.render();
    // Scrolled down to the section, for the snapshot.
    let over = widgets::find(&ui.app, "lightroom.report")
        .expect("report")
        .point(0.5, 0.5);
    for _ in 0..20 {
        for (delay, event) in widgets::scroll(over, 0.0, -60.0) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
        }
        ui.wait(1_000);
        ui.render();
    }
    assert!(widgets::find(&ui.app, "lightroom.develop.report").is_ok());
    ui.snapshot("lightroom-develop-dry-run");

    // Overwrite: harbour's edit would go, and the note says so.
    run("lightroom.develop", json!({"policy": "overwrite"})).expect("policy");
    assert_eq!(state.get_develop_policy(), 1);
    assert_eq!(value("Will import"), "2");
    assert_eq!(value("Edits replaced"), "1");
    assert!(develop("Edited here").is_none());
    assert_eq!(
        develop("Carried").expect("carried").1,
        "1 crop, 1 mask on 1 photo, 2 spots on 1 photo"
    );
    assert!(state.get_develop_warning());
    assert_eq!(
        state.get_develop_note(),
        "Replaces the edits of 1 photo edited here with Lightroom's develop. Undo brings them \
         back."
    );
    assert!(
        details().contains(&"CropLeft: 1 mapped".to_owned()),
        "{:#?}",
        details()
    );
    assert!(run("lightroom.develop", json!({"policy": "lightroom"})).is_err());
    // It fits a 13" screen with the details open.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    state.set_develop_details_open(true);
    for id in [
        "lightroom.dialog",
        "lightroom.import",
        "lightroom.develop",
        "lightroom.develop.policy",
    ] {
        let (x, y, w, h) = widgets::find(&ui.app, id).expect(id).rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + w <= 1440.5 && y + h <= 891.5,
            "{id} at {x} {y} {w} {h}"
        );
    }
    state.set_develop_details_open(false);
    ui.app.window().set_size(slint::LogicalSize::new(
        super::WIDTH as f32,
        super::HEIGHT as f32,
    ));
    ui.snapshot("lightroom-develop-overwrite");

    // The import: one step with the rest; ΔE is measured afterwards.
    run("lightroom.import", Value::Null).expect("import");
    wait(&mut ui);
    let status = app.global::<LibraryState>().get_status_label().to_string();
    assert!(status.contains("develop settings for 2 photos"), "{status}");
    assert!(library.borrow().lightroom_delta_e_progress().is_some());
    let carried = adjustments(&harbour);
    assert!(!carried.geometry.is_default(), "the crop");
    assert_eq!(carried.masks.len(), 1, "the radial");
    assert_eq!(carried.spots.len(), 2);
    assert!((carried.light.exposure_ev - 0.35).abs() < 1e-6);
    assert!(adjustments(&beach).masks.is_empty(), "no AI mask");

    library
        .borrow_mut()
        .select_ids(std::slice::from_ref(&harbour), &harbour);
    run("view.info", json!({"shown": true})).expect("info");
    wait_until(&mut ui, &library, "the Info panel", |_| true);
    assert_eq!(
        lightroom_info(&library, "Develop").as_deref(),
        Some(
            "From Lightroom: Crop, lens corrections off, white balance, 1 mask, 2 spots and \
             2 other settings"
        )
    );
    assert_eq!(
        lightroom_info(&library, "Not carried").as_deref(),
        Some("Noise reduction (not in PWL yet)")
    );
    wait_until(&mut ui, &library, "the ΔE measurement", |library| {
        library.lightroom_delta_e_progress().is_none()
    });
    let status = app.global::<LibraryState>().get_status_label().to_string();
    eprintln!("{status}");
    assert!(
        status.starts_with("Imported develop settings: mean ΔE "),
        "{status}"
    );
    let delta_e = lightroom_info(&library, "ΔE").expect("ΔE");
    assert!(
        delta_e.ends_with(" against Lightroom's preview"),
        "{delta_e}"
    );
    // Scrolled down to the Lightroom section, for the snapshot.
    let rows = widgets::find(&ui.app, "info.rows")
        .expect("Info's rows")
        .point(0.5, 0.5);
    for _ in 0..30 {
        for (delay, event) in widgets::scroll(rows, 0.0, -60.0) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
        }
        ui.wait(1_000);
        ui.render();
    }
    ui.snapshot("lightroom-develop-info");

    // Undo takes the develop back with the import; redo brings it again.
    let undone = library.borrow_mut().undo().expect("undo").expect("a step");
    assert!(
        undone.label.starts_with("Import from Lightroom"),
        "{undone:?}"
    );
    for photo in [&harbour, &beach] {
        assert!(undone.settings_changed.contains(photo), "{undone:?}");
    }
    let restored = adjustments(&harbour);
    assert!(restored.masks.is_empty() && restored.spots.is_empty());
    assert!(
        (restored.light.exposure_ev - 0.7).abs() < 1e-6,
        "ours again"
    );
    assert_eq!(
        adjustments(&beach),
        develop_settings::Adjustments::default()
    );
    wait_until(&mut ui, &library, "the Info panel", |_| true);
    assert_eq!(lightroom_info(&library, "Develop"), None);
    let redone = library.borrow_mut().redo().expect("redo").expect("a step");
    assert!(redone.settings_changed.contains(&harbour));
    assert_eq!(adjustments(&harbour).masks.len(), 1);
    wait_until(&mut ui, &library, "the Info panel", |_| true);
    assert!(lightroom_info(&library, "Develop").is_some());

    // Again: both are edited here now, so the default policy brings none.
    run(
        "lightroom.open",
        json!({"path": fixture.catalog.display().to_string()}),
    )
    .expect("open again");
    wait(&mut ui);
    assert!(!state.get_import_develop(), "off again for each catalog");
    run("lightroom.develop", json!({"import": true})).expect("develop");
    wait(&mut ui);
    assert_eq!(value("Edited here"), "2");
    assert_eq!(value("Will import"), "0");
    run("lightroom.cancel", Value::Null).expect("close");

    assert_eq!(file_state(&fixture.catalog), untouched);
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
