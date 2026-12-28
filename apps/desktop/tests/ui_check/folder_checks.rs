//! FOLDERS (#227 step 2) on the real window, catalog and Library: every
//! catalogued folder grouped by volume with counts that include
//! subfolders, Include Subfolders, adding a folder (`library.folder.add`) with nesting,
//! revealing the source's row, a volume's own name, offline greying and
//! the background check when a volume connects, which adds nothing (#399). The scheduler's
//! own logic is checked in `library-index`'s tests.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use catalog_sqlite::VolumeState;
use library_index::VolumeEvent;
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{Harness, wait_for_grid};
use crate::control::widgets;
use crate::library::{self, LibraryController};
use crate::{CollectionState, LibraryState, install_library};

/// Drains until `done` holds.
fn wait_until(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&LibraryController) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if done(&library.borrow()) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn link(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().expect("parent")).expect("folder");
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).expect("copy fixture");
    }
}

fn rows(library: &LibraryController) -> Vec<Value> {
    library.inspect_collections()["sidebar"]["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The FOLDERS row named `name` (the first, in sidebar order).
fn folder_row(library: &LibraryController, name: &str) -> Option<Value> {
    rows(library)
        .into_iter()
        .find(|row| row["kind"] == "folder" && row["name"] == name)
}

fn row_index(library: &LibraryController, key: &str) -> i32 {
    let index = rows(library)
        .iter()
        .position(|row| row["key"] == key)
        .unwrap_or_else(|| panic!("no row {key}"));
    i32::try_from(index).expect("index")
}

fn volume_busy(library: &LibraryController, key: &str) -> Option<bool> {
    rows(library)
        .iter()
        .find(|row| row["key"] == key)
        .and_then(|row| row["busy"].as_bool())
}

/// The catalogued folders on the volume, as `ui.inspect` lists them.
fn catalogued(library: &LibraryController) -> Vec<(String, u64)> {
    library.inspect_folders()["folders"]["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|volume| volume["folders"].as_array().cloned().unwrap_or_default())
        .map(|folder| {
            (
                folder["name"].as_str().unwrap_or_default().to_owned(),
                folder["photos"].as_u64().unwrap_or(0),
            )
        })
        .collect()
}

#[test]
fn folders_group_by_volume_count_subfolders_nest_and_synchronise() {
    require_raw_fixtures!([
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "pentax-k10d-iso100.pef"
    ]);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv227s2-folders-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    // photos/Rome/{gfx, Day 2/x-pro2} and photos/Oslo/k10d.
    let photos = workspace.join("photos");
    let (rome, oslo) = (photos.join("Rome"), photos.join("Oslo"));
    let day = rome.join("Day 2");
    link(
        &fixtures.join("fujifilm-gfx-50r-iso100-compressed.raf"),
        &rome.join("gfx.raf"),
    );
    link(
        &fixtures.join("fujifilm-x-pro2-iso500-compressed.raf"),
        &day.join("x-pro2.raf"),
    );
    link(
        &fixtures.join("pentax-k10d-iso100.pef"),
        &oslo.join("k10d.pef"),
    );
    let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let sidebar = app.global::<CollectionState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let source = |library: &RefCell<LibraryController>| {
        library.borrow().inspect_collections()["source"].clone()
    };

    for id in ["library.folder.add", "library.folder.sync"] {
        assert!(
            commands
                .describe()
                .as_array()
                .expect("list")
                .iter()
                .any(|command| command["id"] == id),
            "{id}"
        );
    }

    // Opening Rome (`library.open_folder`): This Mac ▸ Rome (2, Day 2's photo included)
    // ▸ Day 2 (1).
    run("library.open_folder", json!({ "path": rome })).expect("open Rome");
    wait_for_grid(&mut ui, &library, 2);
    wait_until(&mut ui, &library, "Rome's row", |library| {
        folder_row(library, "Rome").is_some_and(|row| row["count"] == "2")
    });
    let volume = library
        .borrow()
        .folder()
        .and_then(|(_, volume)| volume)
        .expect("volume");
    let volume_key = format!("volume.{}", volume.value());
    let rome_row = folder_row(&library.borrow(), "Rome").expect("Rome");
    let rome_key = rome_row["key"].as_str().expect("key").to_owned();
    assert_eq!(rome_row["current"], true, "{rome_row}");
    assert_eq!(rome_row["expanded"], true, "a catalogued folder is open");
    let day_row = folder_row(&library.borrow(), "Day 2").expect("Day 2 under Rome");
    let day_key = day_row["key"].as_str().expect("key").to_owned();
    assert_eq!(day_row["count"], "1");
    assert_eq!(day_row["depth"], 3);
    let report = library.borrow().inspect_collections();
    assert_eq!(report["sidebar"]["sections"]["folders"], true);
    assert!(
        report["sidebar"]["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .all(|row| row["key"] != "folder"),
        "CATALOG no longer lists the folder opened last"
    );
    let volume_row = rows(&library.borrow())
        .into_iter()
        .find(|row| row["key"] == volume_key.as_str())
        .expect("This Mac's row");
    assert_eq!(volume_row["kind"], "volume-system");
    assert_eq!(volume_row["name"], "This Mac");
    assert_eq!(volume_row["count"], "2");
    assert_eq!(source(&library)["subfolders"], true);
    for id in [
        "sidebar.section.folders".to_owned(),
        format!("sidebar.{volume_key}"),
        format!("sidebar.{rome_key}"),
        format!("sidebar.{day_key}"),
        "header.subfolders".to_owned(),
    ] {
        widgets::find(&app, &id).unwrap_or_else(|error| panic!("{error}"));
    }
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");

    // Include Subfolders off: Rome's own photo only; the header's toggle
    // and the menu follow.
    run("library.source", json!({ "subfolders": false })).expect("subfolders off");
    wait_for_grid(&mut ui, &library, 1);
    assert!(!state.get_include_subfolders());
    assert_eq!(source(&library)["subfolders"], false);
    assert_eq!(
        folder_row(&library.borrow(), "Rome").expect("Rome")["count"],
        "2"
    );
    let rome_index = row_index(&library.borrow(), &rome_key);
    sidebar.invoke_row_action(rome_index, "subfolders".into());
    wait_for_grid(&mut ui, &library, 2);
    assert!(state.get_include_subfolders());

    // A click on Day 2 shows it; the sidebar names the folder (the header
    // no longer does, #411) and `reveal` finds its row again once Rome is
    // closed.
    super::click_id(&mut ui, &format!("sidebar.{day_key}"));
    wait_for_grid(&mut ui, &library, 1);
    assert_eq!(source(&library)["kind"], "folder");
    // As FOLDERS shows it, from the catalogued folder down.
    assert_eq!(state.get_source_label(), "This Mac ▸ Rome ▸ Day 2");
    run(
        "library.sidebar",
        json!({ "section": rome_key, "expanded": false }),
    )
    .expect("close Rome");
    assert!(folder_row(&library.borrow(), "Day 2").is_none());
    run("library.sidebar", json!({ "reveal": true })).expect("reveal");
    let day_row = folder_row(&library.borrow(), "Day 2").expect("revealed");
    assert_eq!(day_row["current"], true, "{day_row}");

    // The volume's row shows every photo on it from the catalog.
    super::click_id(&mut ui, &format!("sidebar.{volume_key}"));
    wait_for_grid(&mut ui, &library, 2);
    assert_eq!(source(&library)["kind"], "volume");

    // `library.folder.add` catalogues Oslo in the background, leaving
    // the source; the volume's grid takes its photo in.
    run("library.folder.add", json!({ "path": oslo })).expect("add Oslo");
    wait_until(&mut ui, &library, "Oslo catalogued", |library| {
        folder_row(library, "Oslo").is_some_and(|row| row["count"] == "1")
    });
    wait_for_grid(&mut ui, &library, 3);
    assert_eq!(source(&library)["kind"], "volume");
    assert_eq!(
        catalogued(&library.borrow()),
        vec![("Oslo".to_owned(), 1), ("Rome".to_owned(), 2)]
    );

    // Adding their parent makes it the catalogued folder; Rome and Oslo
    // show inside it.
    run("library.folder.add", json!({ "path": photos })).expect("add photos");
    wait_until(&mut ui, &library, "photos catalogued", |library| {
        catalogued(library) == vec![("photos".to_owned(), 3)]
    });
    let photos_row = folder_row(&library.borrow(), "photos").expect("photos");
    assert_eq!(photos_row["count"], "3");
    let rome_row = folder_row(&library.borrow(), "Rome").expect("Rome inside photos");
    assert_eq!(rome_row["depth"], 3);
    assert_eq!(
        library.borrow().inspect_folders()["folders"]["volumes"][0]["folders"][0]["path"],
        canonical(&photos).display().to_string()
    );

    // Adding photos walks it in the background, adding; let that end
    // first, or it would take in the copy below.
    wait_until(&mut ui, &library, "the add's walk to end", |library| {
        library.inspect_folders()["scans"]
            .as_array()
            .is_some_and(Vec::is_empty)
            && volume_busy(library, &volume_key) == Some(false)
    });

    // Check Photos on the source's volume walks in the background and
    // adds nothing (#399): a photo copied in meanwhile stays out.
    link(
        &fixtures.join("pentax-k10d-iso100.pef"),
        &oslo.join("k10d copy.pef"),
    );
    assert!(commands.is_enabled("library.folder.sync"));
    run("library.folder.sync", json!({})).expect("check");
    assert!(state.get_status_label().contains("Checking This Mac"));
    assert_eq!(volume_busy(&library.borrow(), &volume_key), Some(true));
    // The volume's spinner stops after the walk.
    wait_until(&mut ui, &library, "the walk to end", |library| {
        library.inspect_folders()["scans"]
            .as_array()
            .is_some_and(Vec::is_empty)
            && volume_busy(library, &volume_key) == Some(false)
    });
    assert_eq!(
        folder_row(&library.borrow(), "Oslo").expect("Oslo")["count"],
        "1"
    );
    assert!(
        !state.get_status_label().contains("Checking"),
        "{}",
        state.get_status_label()
    );

    // The volume's own name in the app: Rename… on its row.
    let volume_index = row_index(&library.borrow(), &volume_key);
    sidebar.invoke_row_action(volume_index, "rename-volume".into());
    assert_eq!(
        library.borrow().inspect_collections()["collection_dialog"],
        "rename-volume"
    );
    assert_eq!(sidebar.get_dialog_name(), "This Mac");
    sidebar.set_dialog_name("Studio".into());
    sidebar.invoke_dialog_confirm();
    // The monitor stores the name and reports the volumes again.
    let named = |name: &'static str| {
        let key = volume_key.clone();
        move |library: &LibraryController| {
            rows(library)
                .iter()
                .any(|row| row["key"] == key.as_str() && row["name"] == name)
        }
    };
    wait_until(&mut ui, &library, "Studio", named("Studio"));
    assert!(library.borrow().inspect_collections()["collection_dialog"].is_null());
    sidebar.invoke_row_action(volume_index, "rename-volume".into());
    sidebar.set_dialog_name(String::new().into());
    sidebar.invoke_dialog_confirm();
    wait_until(&mut ui, &library, "This Mac again", named("This Mac"));

    // Unplugged, the volume and its folders dim and say offline; when it
    // comes back its folders are checked in the background, adding
    // nothing.
    let statuses = |state: VolumeState| {
        let mut statuses = library.borrow().volume_statuses().to_vec();
        for status in &mut statuses {
            if status.volume.id == volume {
                status.volume.state = state;
            }
        }
        statuses
    };
    let offline = statuses(VolumeState::Offline);
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Volumes {
            volumes: offline,
            came_online: Vec::new(),
            went_offline: vec![volume],
        }]);
    ui.render();
    let volume_row = rows(&library.borrow())
        .into_iter()
        .find(|row| row["key"] == volume_key.as_str())
        .expect("row");
    assert_eq!(volume_row["badge"], "offline", "{volume_row}");
    assert_eq!(volume_row["dimmed"], true);
    assert_eq!(
        folder_row(&library.borrow(), "photos").expect("photos")["dimmed"],
        true
    );
    ui.snapshot("folders-2-offline");
    link(
        &fixtures.join("fujifilm-gfx-50r-iso100-compressed.raf"),
        &oslo.join("gfx.raf"),
    );
    let online = statuses(VolumeState::Online);
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Volumes {
            volumes: online,
            came_online: vec![volume],
            went_offline: Vec::new(),
        }]);
    assert_eq!(volume_busy(&library.borrow(), &volume_key), Some(true));

    // Every row fits a 13" window beside the grid. (The software
    // renderer's buffer stays the harness's size, so this reads the layout
    // without drawing it.)
    wait_until(&mut ui, &library, "idle", |library| {
        library.inspect_folders()["scans"]
            .as_array()
            .is_some_and(Vec::is_empty)
            && rows(library).iter().all(|row| row["busy"] == false)
            && rows(library)
                .iter()
                .any(|row| row["key"] == "all" && row["count"] == "3")
    });
    assert_eq!(
        folder_row(&library.borrow(), "Oslo").expect("Oslo")["count"],
        "1"
    );
    assert!(
        !state.get_status_label().contains("Checking"),
        "{}",
        state.get_status_label()
    );
    ui.snapshot("folders-1-sidebar");
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    let keys: Vec<String> = rows(&library.borrow())
        .iter()
        .map(|row| row["key"].as_str().unwrap_or_default().to_owned())
        .collect();
    for key in keys {
        let (x, y, width, height) = widgets::find(&app, &format!("sidebar.{key}"))
            .unwrap_or_else(|error| panic!("{error}"))
            .rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + width <= 1440.0 && y + height <= 891.0,
            "{key} at {:?}",
            (x, y, width, height)
        );
    }

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
