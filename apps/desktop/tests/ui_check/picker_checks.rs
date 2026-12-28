//! Native panel requests return before a choice, share a one-panel gate,
//! and resume their callers only after Choose or Cancel.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use serde_json::json;
use slint::ComponentHandle;

use super::Harness;
use crate::library::{self, picker};
use crate::test_support::picker as fake;
use crate::{ExportState, LibraryState, LightroomState, PresetImportState};

fn poll<T>(future: std::pin::Pin<&mut impl Future<Output = T>>) -> Poll<T> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

fn choose(
    future: impl Future<Output = Result<Option<PathBuf>, String>>,
    result: Result<Option<PathBuf>, String>,
    expected: (bool, bool, bool),
    start: Option<&Path>,
) {
    let mut future = std::pin::pin!(future);
    assert!(
        poll(future.as_mut()).is_pending(),
        "must return before Choose"
    );
    let request = fake::pending().expect("pending panel");
    assert_eq!(
        (
            request.directories,
            request.files,
            request.create_directories
        ),
        expected
    );
    assert_eq!(request.start.as_deref(), start);
    let mut duplicate = std::pin::pin!(picker::pick_folder());
    assert_eq!(poll(duplicate.as_mut()), Poll::Ready(Ok(None)));
    assert_eq!(
        fake::pending(),
        Some(request),
        "never replace the first panel"
    );
    fake::complete(result.clone());
    assert_eq!(poll(future.as_mut()), Poll::Ready(result));
}

#[test]
fn native_pickers_suspend_cancel_and_apply_their_results() {
    crate::assert_test_mode();
    let workspace = std::env::temp_dir().join(format!("lysarkiv334-panels-{}", std::process::id()));
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    // Enable only after set_platform: Slint's process-global proxy must
    // stay absent, as in the other checks running on their own threads.
    super::event_queue::enable();
    let library = super::test_library(
        &ui,
        library::LibraryPaths {
            catalog,
            cache_dir: workspace.join("cache"),
        },
    );
    let installed = crate::install_library(&ui.app, &library, &ui.editor);
    ui.editor
        .presets
        .borrow_mut()
        .set_root(Some(&workspace.join("presets")));
    let selected = workspace.join("chosen");
    std::fs::create_dir_all(&selected).expect("folder");

    // Every public picker is pending for both Choose and Cancel, with
    // the same file/folder/create flags and starting folder as before.
    for result in [
        Ok(Some(selected.clone())),
        Ok(None),
        Err("panel failed".to_owned()),
    ] {
        choose(
            picker::pick_folder(),
            result.clone(),
            (true, false, false),
            None,
        );
        choose(
            picker::pick_import_folder(Some(&workspace)),
            result.clone(),
            (true, false, false),
            Some(&workspace),
        );
        choose(
            picker::pick_import_destination(Some(&workspace)),
            result.clone(),
            (true, false, true),
            Some(&workspace),
        );
        choose(
            picker::pick_relink_folder("Missing", Some(&workspace)),
            result.clone(),
            (true, false, false),
            Some(&workspace),
        );
        choose(
            picker::pick_export_folder(Some(&workspace)),
            result.clone(),
            (true, false, true),
            Some(&workspace),
        );
        choose(
            picker::pick_lut_file(),
            result.clone(),
            (false, true, false),
            None,
        );
        choose(
            picker::pick_lightroom_catalog(),
            result.clone(),
            (false, true, false),
            None,
        );
        choose(
            picker::pick_replacement_root("Root", Some(&workspace)),
            result.clone(),
            (true, false, false),
            Some(&workspace),
        );
        choose(
            picker::pick_presets(),
            result.clone(),
            (true, true, false),
            None,
        );
        choose(
            picker::pick_preset_export_folder(),
            result,
            (true, false, true),
            None,
        );
    }

    let commands = Rc::clone(&ui.editor.commands);
    // Commands without a path return immediately; completing the native
    // callback does not synchronously re-enter the app or borrow a controller.
    commands
        .execute("library.folder.add", &json!({}))
        .expect("request");
    assert!(fake::pending().is_some());
    assert!(library.borrow().source().is_none());
    fake::complete(Ok(None));
    ui.render();
    assert!(library.borrow().source().is_none());

    ui.app.global::<LibraryState>().invoke_open_folder();
    assert!(fake::pending().is_some());
    {
        let _borrow = library.borrow_mut();
        fake::complete(Ok(Some(selected.clone())));
    }
    assert!(
        library.borrow().source().is_none(),
        "completion only queues app work"
    );
    ui.render();
    assert!(library.borrow().source().is_some());

    commands
        .execute("library.import.open", &json!({}))
        .expect("import");
    for result in [Ok(None), Ok(Some(selected.clone()))] {
        commands
            .execute("library.import.choose", &json!({}))
            .expect("source picker");
        assert!(fake::pending().is_some());
        fake::complete(result.clone());
        ui.render();
        if result.as_ref().is_ok_and(Option::is_some) {
            assert_eq!(library.borrow().import_source(), Some(selected.clone()));
        }
    }
    commands
        .execute("library.import.mode", &json!({"mode": "copy"}))
        .expect("copy");
    let before = library.borrow().import_destination();
    for result in [Ok(None), Ok(Some(selected.clone()))] {
        commands
            .execute("library.import.destination", &json!({}))
            .expect("destination picker");
        assert!(fake::pending().is_some());
        fake::complete(result.clone());
        ui.render();
        assert_eq!(
            library.borrow().import_destination(),
            if result.as_ref().is_ok_and(Option::is_some) {
                selected.clone()
            } else {
                before.clone()
            }
        );
    }
    commands
        .execute("library.import.cancel", &json!({}))
        .expect("cancel import");

    ui.app.global::<ExportState>().invoke_choose_folder();
    ui.render();
    fake::complete(Ok(Some(selected.clone())));
    ui.render();
    assert_eq!(installed.export.borrow().folder(), Some(selected.clone()));
    ui.app.global::<ExportState>().invoke_choose_folder();
    ui.render();
    fake::complete(Ok(None));
    ui.render();
    assert_eq!(installed.export.borrow().folder(), Some(selected.clone()));

    for command in ["preset_import.open", "develop.preset.import"] {
        commands
            .execute(command, &json!({}))
            .expect("preset request");
        assert!(fake::pending().is_some());
        fake::complete(Ok(None));
        ui.render();
        assert!(!ui.app.global::<PresetImportState>().get_open());
        commands
            .execute(command, &json!({}))
            .expect("preset request");
        fake::complete(Ok(Some(workspace.join("missing.xmp"))));
        ui.render();
        assert!(
            ui.app.global::<PresetImportState>().get_open(),
            "chosen path opens the review"
        );
        commands
            .execute("preset_import.close", &json!({}))
            .expect("close review");
    }
    commands
        .execute("develop.preset.export", &json!({"name": "Missing"}))
        .expect("export picker");
    assert!(fake::pending().is_some());
    fake::complete(Ok(None));
    ui.render();

    ui.app.global::<LibraryState>().set_active(false);
    ui.app.set_controls_enabled(true);
    commands
        .execute("develop.lut.import", &json!({}))
        .expect("LUT picker");
    fake::complete(Ok(None));
    ui.render();
    commands
        .execute("develop.lut.import", &json!({}))
        .expect("LUT picker again");
    fake::complete(Ok(Some(workspace.join("missing.cube"))));
    ui.render();
    assert!(
        !ui.app.get_status_label().is_empty(),
        "chosen LUT errors are surfaced"
    );
    ui.app.global::<LibraryState>().set_active(true);
    ui.app.global::<LightroomState>().invoke_open();
    ui.render();
    let first = fake::pending().expect("Lightroom picker");
    ui.app.global::<LightroomState>().invoke_open();
    ui.render();
    assert_eq!(fake::pending(), Some(first));
    fake::complete(Ok(None));
    ui.render();
    ui.app.global::<LightroomState>().invoke_open();
    ui.render();
    assert!(fake::pending().is_some(), "can reopen after Cancel");
    fake::complete(Err("native panel failure".to_owned()));
    ui.render();
    assert_eq!(
        ui.app.global::<LightroomState>().get_problem(),
        "native panel failure"
    );

    installed.shutdown();
    drop(installed);
    drop(library);
    drop(ui);
    std::fs::remove_dir_all(workspace).expect("cleanup");
}

// Covers the parent `install_library` registers. Test mode never reaches
// `native_choose`, so the native sheet parent itself is a manual check.
#[test]
fn panel_parent_is_the_registered_library_window_with_settings_in_front() {
    crate::assert_test_mode();
    let workspace = std::env::temp_dir().join(format!("lysarkiv334-parent-{}", std::process::id()));
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let ui = Harness::start(&catalog);
    let library = super::test_library(
        &ui,
        library::LibraryPaths {
            catalog,
            cache_dir: workspace.join("cache"),
        },
    );
    let installed = crate::install_library(&ui.app, &library, &ui.editor);
    ui.editor
        .commands
        .execute("app.settings", &json!({"shown": true}))
        .expect("Settings");
    assert_eq!(crate::preferences::inspect()["visible"], true);

    let mut future = std::pin::pin!(picker::pick_folder());
    assert!(poll(future.as_mut()).is_pending());
    assert!(fake::pending().is_some());
    assert!(
        fake::parent_is(&ui.app),
        "the registered parent must be the Library window, not Settings"
    );
    fake::complete(Ok(None));
    assert_eq!(poll(future.as_mut()), Poll::Ready(Ok(None)));

    installed.shutdown();
    drop(installed);
    drop(library);
    drop(ui);
    let _ = std::fs::remove_file(workspace.join("catalog.preferences"));
    std::fs::remove_dir_all(workspace).expect("cleanup");
}
