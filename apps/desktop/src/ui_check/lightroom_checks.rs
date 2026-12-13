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
