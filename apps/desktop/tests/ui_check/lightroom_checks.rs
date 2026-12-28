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

use super::Harness;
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
        PathBuf::from("/tmp").join(format!("lysarkiv227s5-lightroom-ui-{}", std::process::id()));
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
    let library = super::test_library(&ui, paths);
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
        format!("{volume_name}: not connected; 3 photos already in this archive").as_str()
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
    require_raw_fixtures!([
        "fujifilm-x-pro2-iso500-compressed.raf",
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "pentax-k10d-iso100.pef"
    ]);
    use catalog_sqlite::{EditCatalog, PhotoId};

    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace = PathBuf::from("/tmp").join(format!(
        "lysarkiv319-lightroom-develop-{}",
        std::process::id()
    ));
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
    let library = super::test_library(&ui, paths);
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
            .find(|photo| photo.file_name() == name)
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
    assert_eq!(value("With settings"), "3");
    assert_eq!(value("Edited here"), "1");
    assert_eq!(value("Will import"), "2");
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
        details().contains(&"Not carried: AI masks (never carried: no AI): 1 photo".to_owned()),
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
    assert_eq!(value("Will import"), "3");
    assert_eq!(value("Edits replaced"), "1");
    assert!(develop("Edited here").is_none());
    assert_eq!(
        develop("Carried").expect("carried").1,
        "2 crops, 1 mask on 1 photo, 2 spots on 1 photo"
    );
    assert!(state.get_develop_warning());
    assert_eq!(
        state.get_develop_note(),
        "Replaces the edits of 1 photo edited here with Lightroom's develop. Undo brings them \
         back."
    );
    assert!(
        details().contains(&"CropLeft: 2 mapped".to_owned()),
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
    assert!(
        status.contains("develop settings for 3 versions"),
        "{status}"
    );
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
             3 other settings"
        )
    );
    // Its noise reduction is carried (#321): nothing is left behind.
    assert_eq!(
        lightroom_info(&library, "Not carried").as_deref(),
        Some("Nothing")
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

    // Both masters and the copy are edited here now, so the default policy brings none.
    run(
        "lightroom.open",
        json!({"path": fixture.catalog.display().to_string()}),
    )
    .expect("open again");
    wait(&mut ui);
    assert!(!state.get_import_develop(), "off again for each catalog");
    run("lightroom.develop", json!({"import": true})).expect("develop");
    wait(&mut ui);
    assert_eq!(value("Edited here"), "3");
    assert_eq!(value("Will import"), "0");
    run("lightroom.cancel", Value::Null).expect("close");

    assert_eq!(file_state(&fixture.catalog), untouched);
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

use super::*;

/// The catalog file's bytes and modification time.
fn file_state(path: &Path) -> (Vec<u8>, std::time::SystemTime) {
    let bytes = std::fs::read(path).expect("read");
    let modified = std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .expect("mtime");
    (bytes, modified)
}

/// Every file under `folder` (sorted) with its bytes and mtime.
fn tree_state(folder: &Path) -> Vec<(PathBuf, (Vec<u8>, std::time::SystemTime))> {
    let mut files = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let state = file_state(&path);
                files.push((path, state));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!files.is_empty(), "{} is empty", folder.display());
    files
}

/// The Lightroom reference (#185) after the synthetic import: O in Develop
/// shows harbour's Lightroom preview beside our develop (extracted once,
/// oriented, in sRGB), forest says why it has none, harbour again comes
/// from our cache, and the Info panel reports each. Both panes fit a 13"
/// screen.
fn lightroom_reference_shows_beside_develop(
    ui: &mut Harness,
    library: &Rc<RefCell<LibraryController>>,
    harbour: &PhotoId,
) {
    use crate::control::widgets;
    use serde_json::json;

    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let report = || library.borrow().reference_report();
    let settle = |ui: &mut Harness| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            library.borrow_mut().drain();
            ui.render();
            if report()["status"] != "loading" {
                return report();
            }
            assert!(Instant::now() < deadline, "the reference timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let info_value = |label: &str| {
        let info = library.borrow().info_report().expect("info");
        info["sections"]
            .as_array()
            .expect("sections")
            .iter()
            .find(|section| section["title"] == "Lightroom")
            .and_then(|section| {
                section["rows"]
                    .as_array()
                    .expect("rows")
                    .iter()
                    .find(|row| row["label"] == label)
                    .map(|row| row["value"].as_str().expect("value").to_owned())
            })
    };

    // In the grid: Info has a Lightroom section; nothing read yet.
    library
        .borrow_mut()
        .select_ids(std::slice::from_ref(harbour), harbour);
    library.borrow_mut().drain();
    assert_eq!(info_value("Catalog").as_deref(), Some("Synthetic.lrcat"));
    assert!(
        info_value("Path").is_some_and(|path| path.ends_with("2024/harbour.raf")),
        "{:?}",
        info_value("Path")
    );
    assert_eq!(
        info_value("Reference").as_deref(),
        Some("Available (O in Develop)")
    );

    // Off by default; only Develop has it.
    assert!(!commands.is_enabled("view.reference"));
    assert_eq!(report()["shown"], false);
    app.invoke_focus_current();
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.global::<DevelopInput>().set_ready(true);
    ui.app.invoke_focus_current();
    assert!(commands.is_enabled("view.reference"));
    assert_eq!(report()["status"], "off");
    let full = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    assert!(widgets::find(&ui.app, "reference.pane").is_err());

    // O: extracted from Lightroom's preview, once.
    ui.key('o');
    let shown = settle(ui);
    assert_eq!(shown["status"], "shown", "{shown}");
    assert_eq!(shown["source"], "extracted", "{shown}");
    assert_eq!(shown["extracted"], 1);
    assert_eq!(
        (&shown["width"], &shown["height"]),
        (&json!(640), &json!(427))
    );
    assert_eq!(shown["color_profile"], "AdobeRGB", "{shown}");
    assert_eq!(shown["catalog"], "Synthetic.lrcat");
    assert_eq!(shown["chip"], "Lightroom, standard preview");
    assert!(app.global::<ReferenceState>().get_has_image());
    ui.render();
    let pane = widgets::find(&ui.app, "reference.pane")
        .expect("reference pane")
        .rect();
    let develop = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    assert_eq!(pane.0, full.0, "the reference is on the left");
    assert!(
        develop.0 > pane.0 + pane.2 - 0.5,
        "ours on the right: {develop:?}"
    );
    assert!((pane.2 - develop.2).abs() < 1.0, "{pane:?} {develop:?}");
    ui.snapshot("lightroom-reference");
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for id in ["reference.pane", "develop.viewport"] {
        let (x, y, w, h) = widgets::find(&ui.app, id).expect(id).rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + w <= 1440.5 && y + h <= 891.5 && w > 300.0,
            "{id} at {x} {y} {w} {h} does not fit 1440x891"
        );
    }
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();

    // Forest: Lightroom never rendered it; the pane says so.
    commands
        .execute("nav.step", &json!({"delta": -1}))
        .expect("step");
    let none = settle(ui);
    assert_eq!(none["status"], "none", "{none}");
    assert_eq!(none["reason"], "not_rendered", "{none}");
    assert_eq!(
        none["message"],
        "No Lightroom reference: Lightroom never rendered a preview."
    );
    assert!(!app.global::<ReferenceState>().get_has_image());
    ui.snapshot("lightroom-reference-missing");
    assert_eq!(
        info_value("Reference").as_deref(),
        Some("None: Lightroom never rendered a preview")
    );

    // Harbour again: from our cache; Lightroom's files are not read.
    commands
        .execute("nav.step", &json!({"delta": 1}))
        .expect("step");
    let cached = settle(ui);
    assert_eq!(cached["source"], "cache", "{cached}");
    assert_eq!(
        (&cached["extracted"], &cached["from_cache"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(cached["orientation"], shown["orientation"]);
    assert_eq!(
        info_value("Reference").as_deref(),
        Some("Cached, 640 × 427 (O in Develop)")
    );

    // Off again: one pane.
    commands
        .execute("view.reference", &json!({"shown": false}))
        .expect("off");
    ui.render();
    assert_eq!(report()["status"], "off");
    assert!(widgets::find(&ui.app, "reference.pane").is_err());
    let back = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    assert_eq!(back, full);
    browse::show_grid(&ui.app, library);
}

/// File > Import Lightroom Catalog… (#185) on the synthetic catalog: the
/// dry run reports before anything is written, a moved root folder is
/// pointed at its new place, the policy changes the counts, and the import
/// is one archive undo step that links each photo to its Lightroom image.
/// It brings Lightroom's keyword tree and collections (#228 step 4): the
/// dry run's COLLECTIONS AND KEYWORDS section, "Also import unused
/// keywords" and the details' disclosure; undo takes them out again. The
/// `.lrcat` and its lock file are never changed. The dialog fits the
/// harness window and a 13" screen.
pub(super) fn lightroom_import_reports_a_dry_run_and_imports_as_one_undo_step() {
    require_raw_fixtures!([
        "fujifilm-x-pro2-iso500-compressed.raf",
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "pentax-k10d-iso100.pef"
    ]);
    use crate::control::widgets;
    use lightroom_import::synthetic;
    use serde_json::{Value, json};
    use slint::Model;

    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("desktop-lightroom-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let fixture = synthetic::create(&workspace.join("lightroom")).expect("fixture");
    // Real originals behind the synthetic paths, so the grid shows them.
    for (raw, original) in [
        ("fujifilm-x-pro2-iso500-compressed.raf", "2024/harbour.raf"),
        ("fujifilm-gfx-50r-iso100-compressed.raf", "2024/beach.raf"),
        ("pentax-k10d-iso100.pef", "2024/forest.pef"),
    ] {
        std::fs::copy(fixtures.join(raw), fixture.root.join(original)).expect("original");
    }
    let lock = fixture.catalog.with_extension("lrcat.lock");
    std::fs::write(&lock, b"").expect("lock");
    let untouched = (file_state(&fixture.catalog), file_state(&lock));
    let previews = lightroom_import::previews_beside(&fixture.catalog);
    let previews_untouched = tree_state(&previews);

    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let lightroom = Rc::clone(&installed.lightroom);
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let wait = |ui: &mut Harness| {
        let applied = lightroom.borrow_mut().wait();
        lightroom::finish(&lightroom, &library, applied);
        ui.render();
    };

    library
        .borrow_mut()
        .open_folder(&fixture.root.join("2024"))
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let harbour = library
        .borrow()
        .photos()
        .iter()
        .find(|photo| photo.file_name() == "harbour.raf")
        .map(|photo| photo.id.clone())
        .expect("harbour");
    let culling_of = |id: &PhotoId| library.borrow().culling_of(id).expect("culling");
    // One value of ours: harbour's rating, which the default policy keeps.
    library
        .borrow_mut()
        .select_ids(std::slice::from_ref(&harbour), &harbour);
    app.invoke_focus_current();
    ui.key('1');
    assert_eq!(culling_of(&harbour).rating, 1);

    // The dry run: nothing is written while it shows.
    assert!(state.get_available());
    run(
        "lightroom.open",
        json!({"path": fixture.catalog.display().to_string()}),
    )
    .expect("open the catalog");
    assert!(state.get_dialog_open());
    wait(&mut ui);
    assert!(state.get_has_report(), "{}", state.get_problem());
    assert_eq!(state.get_catalog_name(), "Synthetic.lrcat");
    assert_eq!(state.get_import_label(), "Import 3 Photos");
    assert_eq!(state.get_problem(), "");
    let count = |label: &str| {
        state
            .get_counts()
            .iter()
            .find(|count| count.label == label)
            .map(|count| count.value.to_string())
            .unwrap_or_else(|| panic!("no {label}"))
    };
    assert_eq!(count("In the catalog"), "7");
    assert_eq!(count("Found on disk"), "3");
    assert_eq!(count("Missing"), "2");
    assert_eq!(count("Virtual copies"), "1");
    let details: Vec<_> = state.get_copy_details().iter().collect();
    let [copy] = details.as_slice() else {
        panic!("{details:?}")
    };
    assert!(copy.contains("harbour.raf - Copy 1"));
    assert!(copy.contains("Rating: 4★; master: 3★"));
    assert!(copy.contains("Mouritz/Hørslev"));
    assert_eq!(count("Other formats"), "1");
    // Lightroom has a preview of harbour and beach, not of forest.
    assert_eq!(count("Lightroom previews"), "2");
    let notes = || -> Vec<String> {
        state
            .get_notes()
            .iter()
            .map(|note| note.to_string())
            .collect()
    };
    assert!(
        notes()
            .iter()
            .any(|note| note.contains("no preview of 1 photo") && note.contains("forest.PEF")),
        "{:#?}",
        notes()
    );
    let rating = state
        .get_fields()
        .iter()
        .find(|field| field.label == "Rating")
        .expect("rating");
    assert_eq!(
        (
            rating.in_lightroom.as_str(),
            rating.conflicts.as_str(),
            rating.changes.as_str()
        ),
        ("2", "1", "1"),
        "harbour's rating is ours and stays"
    );
    let labels: Vec<(String, String)> = state
        .get_labels()
        .iter()
        .map(|label| (label.label.to_string(), label.value.to_string()))
        .collect();
    assert!(labels.contains(&("Good to Use".to_owned(), "Green".to_owned())));
    assert!(labels.contains(&("Client A".to_owned(), "not imported".to_owned())));
    assert_eq!(culling_of(&harbour).color_label, ColorLabel::None);

    // COLLECTIONS AND KEYWORDS (#228 step 4).
    let tree = |label: &str| {
        state
            .get_tree()
            .iter()
            .find(|count| count.label == label)
            .map(|count| (count.value.to_string(), count.detail.to_string()))
            .unwrap_or_else(|| panic!("no {label}: {:?}", state.get_tree()))
    };
    assert_eq!(tree("Keywords").0, "6");
    assert_eq!(tree("Unused keywords").0, "2");
    assert_eq!(tree("Collections").0, "4");
    assert_eq!(
        tree("Smart collections"),
        (
            "2".to_owned(),
            "1 imported, 1 skipped; listed in the details".to_owned()
        )
    );
    assert_eq!(state.get_unused_label(), "Also import unused keywords (2)");
    run("lightroom.unused", json!({"include": true})).expect("unused");
    assert!(state.get_include_unused());
    assert_eq!(tree("Keywords").0, "8");
    run("lightroom.unused", json!({"include": false})).expect("unused");
    assert_eq!(tree("Keywords").0, "6");
    let details: Vec<String> = state
        .get_details()
        .iter()
        .map(|detail| detail.to_string())
        .collect();
    assert!(
        details.iter().any(|detail| detail
            .contains("Trips \u{203a} Located: hasGPSData == true (GPS data is not kept here)")),
        "{details:#?}"
    );
    assert!(
        details.iter().any(|detail| detail.contains("A|B  →  A-B")),
        "{details:#?}"
    );

    let roots: Vec<LightroomRoot> = state.get_roots().iter().collect();
    assert_eq!(roots.len(), 2);
    let moved = roots
        .iter()
        .find(|root| root.recorded == fixture.moved_root.as_str())
        .expect("the moved root")
        .index;
    assert!(
        !roots
            .iter()
            .find(|root| root.index == moved)
            .expect("root")
            .found
    );

    // Every control is labelled; the report scrolls inside the window.
    ui.snapshot("lightroom-dry-run");
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    for id in [
        "lightroom.dialog".to_owned(),
        "lightroom.report".to_owned(),
        "lightroom.policy".to_owned(),
        "lightroom.close".to_owned(),
        "lightroom.import".to_owned(),
        "lightroom.unused".to_owned(),
        format!("lightroom.root.{moved}.choose"),
    ] {
        assert!(widgets::find(&ui.app, &id).is_ok(), "{id} is missing");
    }
    let inside = |ui: &Harness, width: f32, height: f32| {
        for id in [
            "lightroom.dialog",
            "lightroom.import",
            "lightroom.policy",
            "lightroom.unused",
        ] {
            let (x, y, w, h) = widgets::find(&ui.app, id).expect(id).rect();
            assert!(
                x >= 0.0 && y >= 0.0 && x + w <= width + 0.5 && y + h <= height + 0.5,
                "{id} at {x} {y} {w} {h} is outside {width}x{height}"
            );
        }
    };
    inside(&ui, WIDTH as f32, HEIGHT as f32);
    // On a 13" MacBook (1440x900 less the title bar).
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    inside(&ui, 1440.0, 891.0);
    // The details, open: the report scrolls, the buttons stay.
    state.set_details_open(true);
    inside(&ui, 1440.0, 891.0);
    // Tall enough to show the whole report (laid out, not rendered).
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 2400.0));
    for id in ["lightroom.details", "lightroom.details.list"] {
        assert!(widgets::find(&ui.app, id).is_ok(), "{id} is missing");
    }
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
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
    assert!(widgets::find(&ui.app, "lightroom.details.list").is_ok());
    ui.snapshot("lightroom-tree-details");
    state.set_details_open(false);
    for _ in 0..20 {
        for (delay, event) in widgets::scroll(over, 0.0, 60.0) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
        }
    }
    ui.wait(1_000);
    ui.render();

    // The moved root, pointed at its new folder: one more photo matches.
    run(
        "lightroom.remap",
        json!({"index": moved, "path": fixture.moved.display().to_string()}),
    )
    .expect("remap");
    assert!(state.get_busy());
    wait(&mut ui);
    assert_eq!(state.get_import_label(), "Import 4 Photos");
    assert_eq!(count("Missing"), "1");
    // old.raf's preview is listed, but its file is gone.
    assert_eq!(count("Lightroom previews"), "2");
    assert!(
        notes()
            .iter()
            .any(|note| note.contains("of 2 photos") && note.contains("old.raf")),
        "{:#?}",
        notes()
    );
    let remapped = state
        .get_roots()
        .iter()
        .find(|root| root.index == moved)
        .expect("root");
    assert_eq!(
        remapped.folder,
        fixture.moved.display().to_string().as_str()
    );
    assert!(remapped.found);
    assert!(widgets::find(&ui.app, &format!("lightroom.root.{moved}.reset")).is_ok());
    ui.snapshot("lightroom-remapped");

    // Policies change the counts, not the catalog.
    run("lightroom.policy", json!({"policy": "take-lightroom"})).expect("policy");
    assert_eq!(state.get_policy(), 1);
    let changes = |label: &str| {
        state
            .get_fields()
            .iter()
            .find(|field| field.label == label)
            .map(|field| field.changes.to_string())
            .expect("field")
    };
    assert_eq!(changes("Rating"), "3");
    run("lightroom.policy", json!({"policy": "fill-empty"})).expect("policy");
    assert_eq!(changes("Rating"), "2");
    assert!(run("lightroom.policy", json!({"policy": "newest"})).is_err());
    assert_eq!(culling_of(&harbour).color_label, ColorLabel::None);

    // Import: one undo step, the dialog closes, the grid shows it.
    run("lightroom.import", Value::Null).expect("import");
    assert!(state.get_importing());
    assert!(
        state.get_cancellable(),
        "an import can be cancelled atomically"
    );
    wait(&mut ui);
    assert!(!state.get_dialog_open());
    assert!(
        app.global::<LibraryState>()
            .get_status_label()
            .starts_with("Imported from Synthetic.lrcat: 4 photos changed"),
        "{}",
        app.global::<LibraryState>().get_status_label()
    );
    let imported = culling_of(&harbour);
    assert_eq!(
        (imported.flag, imported.rating, imported.color_label),
        (Flag::Picked, 1, ColorLabel::Red),
        "our rating stays; the flag and label fill in"
    );
    let photo = |id: &PhotoId| {
        library
            .borrow()
            .photos()
            .into_iter()
            .find(|photo| &photo.id == id)
            .cloned()
            .expect("photo")
    };
    let descriptive = photo(&harbour)
        .effective_descriptive()
        .cloned()
        .unwrap_or_default();
    assert_eq!(descriptive.title.as_deref(), Some("Harbour lights"));
    assert_eq!(
        descriptive.keywords,
        ["Copenhagen", "Holiday", "Mouritz/Hørslev"]
    );
    let separate = || catalog_sqlite::Library::open(&catalog).expect("catalog");
    let collection_names = || -> Vec<String> {
        let mut names: Vec<String> = separate()
            .collections()
            .expect("collections")
            .into_iter()
            .map(|collection| collection.name)
            .collect();
        names.sort();
        names
    };
    assert!(
        collection_names().contains(&"Quick Collection (Lightroom)".to_owned()),
        "{:?}",
        collection_names()
    );
    assert!(collection_names().contains(&"Trips".to_owned()));
    assert!(
        separate()
            .keyword_tree()
            .expect("keywords")
            .find_path(&["Places", "Denmark", "Copenhagen"])
            .is_some()
    );

    let undone = library.borrow_mut().undo().expect("undo").expect("a step");
    assert_eq!(undone.label, "Import from Lightroom (4 Photos)");
    let restored = culling_of(&harbour);
    assert_eq!(
        (restored.flag, restored.rating, restored.color_label),
        (Flag::Unflagged, 1, ColorLabel::None)
    );
    assert_eq!(
        photo(&harbour)
            .effective_descriptive()
            .and_then(|d| d.title.clone()),
        None
    );
    assert!(!collection_names().contains(&"Trips".to_owned()));
    assert!(separate().keyword_tree().expect("keywords").is_empty());
    library.borrow_mut().redo().expect("redo").expect("a step");
    assert_eq!(culling_of(&harbour).color_label, ColorLabel::Red);
    assert!(collection_names().contains(&"Trips".to_owned()));

    lightroom_reference_shows_beside_develop(&mut ui, &library, &harbour);
    assert_eq!(
        tree_state(&previews),
        previews_untouched,
        "Lightroom's previews are never changed"
    );

    // The phase-2 hook: the photo knows its Lightroom image.
    let links = catalog_sqlite::Library::open(&catalog)
        .expect("catalog")
        .lightroom_links(&harbour)
        .expect("links");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].image.image_id, 1);
    assert_eq!(
        links[0].image.image_uuid,
        "00000000-0000-4000-8000-000000000001"
    );
    let collections: Vec<String> = links[0]
        .image
        .collections
        .iter()
        .map(|collection| collection.path.join(" › "))
        .collect();
    assert_eq!(collections, ["Trips › Copenhagen", "Quick Collection"]);

    assert_eq!(
        (file_state(&fixture.catalog), file_state(&lock)),
        untouched,
        "the Lightroom catalog and its lock file are never changed"
    );
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Archive > Apply Lightroom Collections and Keywords… (#228 step 4) on
/// photos imported before: links in the first form and flat keywords. The
/// dry run reads the links and the `.lrcat` (read only) and writes nothing;
/// Apply nests the flat keywords under their Lightroom paths and adds the
/// photos to Lightroom's collections as one archive undo step; a second
/// run finds nothing to do. The dialog fits a 13" screen.
pub(super) fn lightroom_backfill_dry_runs_applies_and_undoes_as_one_step() {
    require_raw_fixtures!([
        "fujifilm-x-pro2-iso500-compressed.raf",
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "pentax-k10d-iso100.pef"
    ]);
    use crate::control::widgets;
    use catalog_sqlite::KeywordTarget;
    use lightroom_import::synthetic;
    use serde_json::{Value, json};
    use slint::Model;

    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("desktop-backfill-check-{}", std::process::id()));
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
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let lightroom = Rc::clone(&installed.lightroom);
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let wait = |ui: &mut Harness| {
        let finished = lightroom.borrow_mut().wait();
        lightroom::finish(&lightroom, &library, finished);
        ui.render();
    };
    library
        .borrow_mut()
        .open_folder(&fixture.root.join("2024"))
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let id_of = |name: &str| {
        library
            .borrow()
            .photos()
            .iter()
            .find(|photo| photo.file_name() == name)
            .map(|photo| photo.id.clone())
            .expect(name)
    };
    let (harbour, beach) = (id_of("harbour.raf"), id_of("beach.raf"));

    // What an import before #228 step 4 left: flat keywords, and links
    // holding the paths as strings.
    let separate = || catalog_sqlite::Library::open(&catalog).expect("catalog");
    let flat: Vec<KeywordTarget> = ["Places", "Denmark", "Copenhagen", "Holiday"]
        .iter()
        .map(|name| KeywordTarget::Path(vec![(*name).to_owned()]))
        .collect();
    separate()
        .assign_keywords(std::slice::from_ref(&harbour), &flat, &[])
        .expect("flat keywords");
    let raw = rusqlite::Connection::open(&catalog).expect("raw");
    let lrcat = fixture.catalog.display().to_string();
    raw.execute(
        "INSERT INTO lightroom_imports (id, catalog_path, policy, summary_json, imported_unix_ms)
         VALUES (1, ?1, 'fill-empty', '{}', 1)",
        [&lrcat],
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
        raw.execute(
            "INSERT INTO lightroom_links (photo_id, catalog_path, import_id, image_id,
                 image_uuid, lightroom_path, keyword_paths_json, collections_json)
             VALUES (?1, ?2, 1, ?3, 'uuid', 'path', ?4, ?5)",
            rusqlite::params![photo.as_str(), lrcat, image, keywords, collections],
        )
        .expect("link");
    }
    drop(raw);

    // The dry run.
    run("lightroom.backfill", json!({})).expect("dry run");
    assert!(state.get_dialog_open() && state.get_backfill());
    wait(&mut ui);
    assert!(state.get_has_report(), "{}", state.get_problem());
    assert_eq!(state.get_problem(), "");
    assert_eq!(state.get_catalog_name(), "Synthetic.lrcat");
    assert_eq!(state.get_import_label(), "Apply to 2 Photos");
    let row = |rows: slint::ModelRc<LightroomCount>, label: &str| {
        rows.iter()
            .find(|count| count.label == label)
            .map(|count| count.value.to_string())
            .unwrap_or_else(|| panic!("no {label}"))
    };
    assert_eq!(row(state.get_counts(), "Linked photos"), "2");
    assert_eq!(row(state.get_counts(), "Will change"), "2");
    assert_eq!(row(state.get_counts(), "Not added back"), "1");
    assert_eq!(row(state.get_tree(), "New keywords"), "2");
    assert_eq!(row(state.get_tree(), "New collections"), "3");
    assert_eq!(row(state.get_tree(), "Added to collections"), "3");
    assert_eq!(row(state.get_tree(), "Flat keywords tidied"), "2");
    let notes: Vec<String> = state
        .get_notes()
        .iter()
        .map(|note| note.to_string())
        .collect();
    assert!(
        notes
            .iter()
            .any(|note| note.starts_with("Synthetic.lrcat was read")),
        "{notes:#?}"
    );
    assert!(
        separate()
            .keyword_tree()
            .expect("keywords")
            .find_path(&["Denmark"])
            .is_some(),
        "the dry run writes nothing"
    );
    ui.snapshot("lightroom-backfill");
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    assert!(widgets::find(&ui.app, "lightroom.policy").is_err());
    assert_eq!(
        run("lightroom.policy", json!({"policy": "take-lightroom"})),
        Err(commands::CommandError::Disabled("lightroom.policy".into()))
    );
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for id in ["lightroom.dialog", "lightroom.import", "lightroom.close"] {
        let (x, y, w, h) = widgets::find(&ui.app, id).expect(id).rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + w <= 1440.5 && y + h <= 891.5,
            "{id} at {x} {y} {w} {h} does not fit 1440x891"
        );
    }
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();

    // Apply: one undo step.
    run("lightroom.backfill", json!({"apply": true})).expect("apply");
    wait(&mut ui);
    assert!(!state.get_dialog_open());
    let status = app.global::<LibraryState>().get_status_label().to_string();
    assert!(
        status.starts_with("Applied Lightroom collections and keywords: 2 photos changed"),
        "{status}"
    );
    let keywords = separate().keyword_tree().expect("keywords");
    assert!(
        keywords
            .find_path(&["Places", "Denmark", "Copenhagen"])
            .is_some()
    );
    assert!(keywords.find_path(&["Denmark"]).is_none());
    let collections: Vec<String> = separate()
        .collections()
        .expect("collections")
        .into_iter()
        .map(|collection| collection.name)
        .collect();
    assert!(collections.contains(&"Quick Collection (Lightroom)".to_owned()));
    assert!(collections.contains(&"S/H".to_owned()));

    let undone = library.borrow_mut().undo().expect("undo").expect("a step");
    assert_eq!(
        undone.label,
        "Apply Lightroom Collections and Keywords (2 Photos)"
    );
    assert!(
        separate()
            .keyword_tree()
            .expect("keywords")
            .find_path(&["Denmark"])
            .is_some()
    );
    library.borrow_mut().redo().expect("redo").expect("a step");
    assert!(
        separate()
            .keyword_tree()
            .expect("keywords")
            .find_path(&["Denmark"])
            .is_none()
    );

    // Again: nothing to do.
    run("lightroom.backfill", json!({})).expect("again");
    wait(&mut ui);
    assert!(state.get_problem().starts_with("Nothing to apply"));
    assert!(run("lightroom.backfill", json!({"apply": true})).is_err());
    run("lightroom.cancel", Value::Null).expect("close");
    assert!(!state.get_dialog_open());

    assert_eq!(
        file_state(&fixture.catalog),
        untouched,
        "the Lightroom catalog is never changed"
    );
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(lightroom_checks;
    lightroom_import_reports_a_dry_run_and_imports_as_one_undo_step,
    lightroom_backfill_dry_runs_applies_and_undoes_as_one_step,
);
