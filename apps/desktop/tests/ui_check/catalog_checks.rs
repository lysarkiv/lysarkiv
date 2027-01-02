use std::path::PathBuf;

use serde_json::json;
use slint::{ComponentHandle, Model};

use super::Harness;
use crate::catalogs::{self, preferences::Preferences};
use crate::library;
use crate::test_support::{picker, when_released};
use crate::{CatalogState, install_library};

fn workspace(name: &str) -> PathBuf {
    // Unique per call, so tests and leftovers never share a catalog.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let path = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!(
            "lysarkiv333-ui-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn switch_item(name: &str, command: &str, panel: bool) {
    let dir = workspace(name);
    let archive = dir.join("Current.lysarkiv");
    drop(catalogs::prepare(&archive, true).unwrap());
    let paths = library::LibraryPaths::for_bundle(&archive);
    let target = dir.join("Trip \"2026\".lysarkiv");
    if command != "catalog.new" {
        drop(catalogs::prepare(&target, true).unwrap());
    }
    let mut ui = Harness::start(&paths.catalog);
    super::event_queue::enable();
    let library = super::test_library(&ui, paths);
    Preferences::remember(&target).unwrap();
    let installed = install_library(&ui.app, &library, &ui.editor);
    assert_eq!(catalogs::inspect(&ui.app)["title"], "Current");
    assert_eq!(
        catalogs::inspect(&ui.app)["path"],
        archive.to_str().unwrap()
    );
    let commands = std::rc::Rc::clone(&ui.editor.commands);
    for kind in ["all", "quick"] {
        commands
            .execute("library.source", &json!({"kind": kind}))
            .unwrap();
    }
    assert!(commands.is_enabled("library.back"));
    if panel {
        commands.execute(command, &json!({})).unwrap();
        let request = picker::pending().unwrap();
        assert_eq!(
            request.save_name.as_deref(),
            (command == "catalog.new").then_some("Untitled.lysarkiv")
        );
        assert!(request.files);
        assert_eq!(request.directories, command == "catalog.open");
        picker::complete(Ok(None));
        ui.render();
        assert!(!ui.app.global::<CatalogState>().get_switching());
        commands.execute(command, &json!({})).unwrap();
        let chosen = if command == "catalog.new" {
            target.with_extension("")
        } else {
            target.clone()
        };
        picker::complete(Ok(Some(chosen)));
        ui.render();
    } else {
        let entry = ui
            .app
            .global::<CatalogState>()
            .get_recent()
            .row_data(0)
            .unwrap();
        let params = serde_json::from_str(entry.params.as_str()).unwrap();
        commands.execute(command, &params).unwrap();
    }
    assert_eq!(
        catalogs::inspect(&ui.app)["pending"],
        target.to_str().unwrap()
    );
    assert!(
        catalogs::prepare(&target, false).is_err(),
        "destination is locked before quitting"
    );
    // The settle timer, with nothing in flight, asks for the restart.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !installed.catalogs.restarting() {
        assert!(std::time::Instant::now() < deadline, "the switch settles");
        ui.wait(40);
        ui.render();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let lock = installed
        .catalogs
        .exec_target()
        .expect("a settled switch restarts");
    assert_eq!(lock.path, target);
    drop(lock);
    drop(when_released(|| catalogs::prepare(&target, false)));
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(installed);
    drop(library);
    let next = super::test_library(&ui, library::LibraryPaths::for_bundle(&target));
    crate::browse::install_callbacks(&ui.app, &next, &ui.editor);
    next.borrow_mut().show_source(library::Source::All).unwrap();
    assert!(!commands.is_enabled("library.back"));
    assert!(!commands.is_enabled("library.forward"));
    next.borrow_mut().shutdown();
    drop(next);
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn catalog_new_save_sheet_creates_and_locks_an_empty_catalog() {
    switch_item("new", "catalog.new", true);
}

#[test]
fn catalog_open_sheet_prepares_an_existing_catalog() {
    switch_item("open", "catalog.open", true);
}

#[test]
fn catalog_recent_uses_the_same_switch_path_and_escapes_file_names() {
    switch_item("recent", "catalog.recent", false);
}

#[test]
fn catalog_missing_recent_explains_the_path_and_preferences_writes_keep_recent() {
    let dir = workspace("missing");
    let current = dir.join("Current.sqlite3");
    let missing = dir.join("Disconnected.lysarkiv");
    let mut ui = Harness::start(&current);
    let library = super::test_library(
        &ui,
        library::LibraryPaths {
            catalog: current.clone(),
            cache_dir: dir.join("cache"),
        },
    );
    Preferences::remember(&missing).unwrap();
    let installed = install_library(&ui.app, &library, &ui.editor);
    let entry = ui
        .app
        .global::<CatalogState>()
        .get_recent()
        .row_data(0)
        .unwrap();
    assert!(!entry.available);
    assert!(entry.label.contains("missing"));
    let commands = std::rc::Rc::clone(&ui.editor.commands);
    let described = commands.describe();
    for (id, label) in [
        ("catalog.open", "Open Archive…"),
        ("lightroom.open", "Import Lightroom Catalog…"),
    ] {
        let command = described
            .as_array()
            .unwrap()
            .iter()
            .find(|command| command["id"] == id)
            .unwrap_or_else(|| panic!("missing command {id}"));
        assert_eq!(command["label"], label);
    }
    assert!(
        commands
            .execute("catalog.recent", &json!({"path": missing}))
            .is_err()
    );
    assert!(!missing.exists());
    commands.execute("catalog.missing", &json!({})).unwrap();
    let problem = crate::help::inspect_problem(&ui.app).to_string();
    assert!(problem.contains("Missing archives"));
    assert!(problem.contains("Disconnected.lysarkiv"));
    commands
        .execute("catalog.at_launch", &json!({"open": "default"}))
        .unwrap();
    commands
        .execute("appearance.theme", &json!({"name": "warm"}))
        .unwrap();
    assert_eq!(Preferences::load().unwrap().recent, vec![missing]);
    assert!(Preferences::load().unwrap().always_default);
    commands
        .execute("catalog.clear_recent", &json!({}))
        .unwrap();
    commands
        .execute("appearance.theme", &json!({"name": "graphite"}))
        .unwrap();
    assert!(
        Preferences::load().unwrap().recent.is_empty(),
        "old snapshots must not restore cleared entries"
    );
    commands.execute("catalog.info", &json!({})).unwrap();
    ui.render();
    assert!(ui.app.global::<CatalogState>().get_info_open());
    let path = crate::control::widgets::find(&ui.app, "catalog.info.path").unwrap();
    assert_eq!(path.to_json()["label"], "Open archive path");
    commands.execute("catalog.info.close", &json!({})).unwrap();
    assert!(!ui.app.global::<CatalogState>().get_info_open());
    ui.render();
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(installed);
    drop(library);
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn catalog_switch_waits_for_move_to_trash_and_its_catalog_commit() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use library_index::{FolderTrash, Trash};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};
    struct PausedTrash {
        gate: Arc<(Mutex<bool>, Condvar)>,
        trash: FolderTrash,
    }
    impl Trash for PausedTrash {
        fn trash(&self, path: &std::path::Path) -> std::io::Result<PathBuf> {
            let (gate, wake) = &*self.gate;
            let mut released = gate.lock().unwrap();
            while !*released {
                released = wake.wait(released).unwrap();
            }
            self.trash.trash(path)
        }
    }
    let dir = workspace("trash");
    let shoot = dir.join("Shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw/pentax-k10d-iso100.pef");
    std::fs::copy(fixture, shoot.join("photo.pef")).unwrap();
    let current = dir.join("Current.sqlite3");
    let mut ui = Harness::start(&current);
    let library = super::test_library(
        &ui,
        library::LibraryPaths {
            catalog: current,
            cache_dir: dir.join("cache"),
        },
    );
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    library.borrow_mut().set_trash(Arc::new(PausedTrash {
        gate: gate.clone(),
        trash: FolderTrash::new(dir.join("Trash")).unwrap(),
    }));
    library.borrow_mut().set_trash_background_from(1);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let commands = std::rc::Rc::clone(&ui.editor.commands);
    commands
        .execute("library.open_folder", &json!({"path": shoot}))
        .unwrap();
    super::wait_for_grid(&mut ui, &library, 1);
    let id = library.borrow().photos()[0].id.clone();
    commands
        .execute(
            "library.photos.remove",
            &json!({"mode": "trash", "ids": [id.as_str()]}),
        )
        .unwrap();
    commands
        .execute("catalog.new", &json!({"path": dir.join("Next.lysarkiv")}))
        .unwrap();
    assert!(library.borrow().trash_busy());
    for _ in 0..5 {
        ui.wait(40);
        ui.render();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !installed.catalogs.restarting(),
        "a switch waits for Move to Trash"
    );
    // Cmd-Q or closing the window now ends the event loop without the switch:
    // the app quits normally and releases the new catalog instead of restarting.
    assert!(installed.catalogs.exec_target().is_none());
    drop(when_released(|| {
        catalogs::prepare(&dir.join("Next.lysarkiv"), false)
    }));
    assert!(!library.borrow_mut().settle_for_catalog_switch().unwrap());
    assert!(shoot.join("photo.pef").exists());
    let (release, wake) = &*gate;
    *release.lock().unwrap() = true;
    wake.notify_all();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !library.borrow_mut().settle_for_catalog_switch().unwrap() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        library.borrow().photos().is_empty(),
        "the catalog half finishes before restart"
    );
    assert!(!shoot.join("photo.pef").exists());
    drop(installed.catalogs.take());
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(installed);
    drop(library);
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn catalog_switch_cancels_an_import_at_its_normal_boundary() {
    use std::time::{Duration, Instant};
    let dir = workspace("import");
    let source = dir.join("Card");
    std::fs::create_dir_all(&source).unwrap();
    for index in 0..250 {
        std::fs::write(source.join(format!("{index:04}.pef")), b"not a RAW").unwrap();
    }
    let current = dir.join("Current.sqlite3");
    let mut ui = Harness::start(&current);
    let library = super::test_library(
        &ui,
        library::LibraryPaths {
            catalog: current,
            cache_dir: dir.join("cache"),
        },
    );
    let installed = install_library(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_import(Some(&source)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ui.app.global::<crate::ImportState>().get_can_start() {
        library.borrow_mut().drain();
        ui.render();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    library.borrow_mut().start_import().unwrap();
    assert!(!library.borrow().inspect_import()["running"].is_null());
    ui.editor
        .commands
        .execute("catalog.new", &json!({"path": dir.join("Next.lysarkiv")}))
        .unwrap();
    assert!(!library.borrow_mut().settle_for_catalog_switch().unwrap());
    while !library.borrow_mut().settle_for_catalog_switch().unwrap() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(library.borrow().inspect_import()["running"].is_null());
    assert_eq!(
        std::fs::read_dir(source).unwrap().count(),
        250,
        "originals stay untouched"
    );
    drop(installed.catalogs.take());
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(installed);
    drop(library);
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}
