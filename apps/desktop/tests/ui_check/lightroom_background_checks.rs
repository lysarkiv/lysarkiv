//! #364: a Lightroom import keeps going with its dialog closed. Its
//! progress and Cancel Import move to the Library's status bar, only one
//! runs at a time, and quitting or switching catalogs asks Cancel import?
//! first, going on once the import has rolled back.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lightroom_import::synthetic;
use serde_json::json;
use slint::ComponentHandle;

use super::{Harness, test_library};
use crate::catalogs;
use crate::control::widgets;
use crate::test_support::when_released;
use crate::{LightroomState, install_library, library};

fn click(ui: &mut Harness, id: &str) {
    ui.render();
    let point = widgets::find(&ui.app, id)
        .unwrap_or_else(|error| panic!("{id}: {error}"))
        .point(0.5, 0.5);
    ui.click(point.x, point.y);
}

fn imports(catalog: &Path) -> usize {
    catalog_sqlite::Library::open(catalog)
        .unwrap()
        .lightroom_imports()
        .unwrap()
        .len()
}

#[test]
fn lightroom_import_runs_in_the_background_and_asks_before_quit_or_switch() {
    let dir: PathBuf = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("pwl364-background-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let fixture = synthetic::create_import_progress(&dir.join("source"), 50_000).unwrap();
    let catalog = dir.join("library.sqlite3");
    let mut ui = Harness::start(&catalog);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: dir.join("cache"),
        },
    );
    let installed = install_library(&ui.app, &library, &ui.editor);
    let commands = std::rc::Rc::clone(&ui.editor.commands);
    let app = ui.app.clone_strong();
    let state = app.global::<LightroomState>();
    let lightroom = &installed.lightroom;
    let start = |ui: &mut Harness| {
        commands
            .execute("lightroom.open", &json!({ "path": fixture.catalog }))
            .unwrap();
        lightroom.borrow_mut().wait();
        assert!(state.get_has_report(), "{}", state.get_problem());
        lightroom.borrow_mut().start_import();
        assert!(state.get_importing() && state.get_dialog_open());
        // Close leaves it running, in the status bar.
        click(ui, "lightroom.close");
        assert!(!state.get_dialog_open() && state.get_importing());
        assert!(state.get_background() && state.get_status_visible());
    };

    // Quit: Keep Importing stays; Cancel Import and Quit rolls back first.
    start(&mut ui);
    assert!(
        state.get_status_label().starts_with("Importing from "),
        "{}",
        state.get_status_label()
    );
    ui.render();
    assert!(widgets::find(&app, "lightroom.status").is_ok());
    assert!(widgets::find(&app, "lightroom.status.progress").is_ok());
    assert!(widgets::find(&app, "lightroom.progress").is_err());
    assert!(!commands.is_enabled("lightroom.open"), "one at a time");
    assert!(commands.is_enabled("lightroom.show") && commands.is_enabled("lightroom.stop"));
    // Show reopens the same progress; closing again hides it.
    click(&mut ui, "lightroom.status.show");
    assert!(state.get_dialog_open() && !state.get_background() && !state.get_status_visible());
    commands.execute("lightroom.cancel", &json!({})).unwrap();
    assert!(state.get_background() && state.get_importing());
    commands.execute("app.quit", &json!({})).unwrap();
    assert_eq!(state.get_confirm(), "quit");
    click(&mut ui, "lightroom.confirm.keep");
    assert_eq!(state.get_confirm(), "");
    assert!(state.get_importing() && !state.get_quit_requested());
    commands.execute("app.quit", &json!({})).unwrap();
    click(&mut ui, "lightroom.confirm.cancel");
    assert!(!state.get_cancellable() && !state.get_quit_requested());
    lightroom.borrow_mut().wait();
    state.invoke_wake();
    assert!(state.get_quit_requested(), "quits once rolled back");
    assert_eq!(
        state.get_status_problem(),
        "Import cancelled; nothing was changed."
    );
    assert!(state.get_status_visible() && !state.get_background());
    assert_eq!(imports(&catalog), 0);
    click(&mut ui, "lightroom.status.dismiss");
    assert!(!state.get_status_visible());
    state.set_quit_requested(false);

    // Cancel Import in the status bar, then one left to finish: its
    // photos appear when it commits, as one undo step.
    start(&mut ui);
    click(&mut ui, "lightroom.status.cancel");
    lightroom.borrow_mut().wait();
    state.invoke_wake();
    assert_eq!(imports(&catalog), 0);
    commands.execute("lightroom.dismiss", &json!({})).unwrap();
    start(&mut ui);
    let started = Instant::now();
    while lightroom.borrow().import_running() {
        assert!(started.elapsed() < Duration::from_secs(120), "import ends");
        state.invoke_wake();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!state.get_status_visible() && !state.get_importing());
    assert!(!state.get_dialog_open(), "a finished import stays closed");
    assert_eq!(imports(&catalog), 1);

    // Switching catalogs asks too, and switches once rolled back.
    start(&mut ui);
    let other = dir.join("Other.sqlite3");
    commands
        .execute("catalog.new", &json!({ "path": other }))
        .unwrap();
    assert_eq!(state.get_confirm(), "switch");
    assert_eq!(catalogs::inspect(&ui.app)["switching"], false);
    commands
        .execute("lightroom.confirm", &json!({ "answer": "cancel" }))
        .unwrap();
    lightroom.borrow_mut().wait();
    state.invoke_wake();
    assert_eq!(imports(&catalog), 1, "the cancelled import changed nothing");
    assert_eq!(
        catalogs::inspect(&ui.app)["pending"],
        other.to_str().unwrap()
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while !installed.catalogs.restarting() {
        assert!(Instant::now() < deadline, "the switch settles");
        ui.wait(40);
        ui.render();
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(
        installed
            .catalogs
            .exec_target()
            .expect("a settled switch restarts"),
    );
    drop(when_released(|| catalogs::prepare(&other, false)));
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(installed);
    drop(library);
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}
