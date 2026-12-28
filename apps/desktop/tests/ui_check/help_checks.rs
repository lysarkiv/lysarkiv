//! Offline Help and keyboard focus after closing preset import.

use std::path::Path;
use std::rc::Rc;

use serde_json::{Value, json};
use slint::ComponentHandle;
use slint::platform::Key;

use super::{Harness, grid_ids, three_fixtures, wait_for_grid};
use crate::library;
use crate::{PresetImportState, install_library};

#[test]
fn the_help_menu_opens_the_guide_and_shortcuts() {
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv255-help-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str| commands.execute(id, &Value::Null);
    let inspect = |ui: &Harness| crate::help::inspect(&ui.app);

    // Outside a bundle, both open the repository's guide.
    run("help.user_guide").expect("the guide");
    let opened = inspect(&ui)["last_opened"].clone();
    assert!(
        opened
            .as_str()
            .is_some_and(|path| path.ends_with("docs/user-guide.md")),
        "{opened}"
    );
    run("help.shortcuts").expect("the shortcuts");
    assert_eq!(inspect(&ui)["last_opened"], opened);

    drop(installed);
    library.borrow_mut().shutdown();
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Closing the preset import review gives the keyboard back for an arrow key,
/// without a click first.
#[test]
fn closing_the_preset_import_review_gives_the_keyboard_back() {
    require_raw_fixtures!(@three);
    let fixtures = three_fixtures();
    let presets =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/preset-import/tests/fixtures");
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv255-help-focus-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    ui.editor
        .presets
        .borrow_mut()
        .set_root(Some(&workspace.join("user")));
    let installed = install_library(&ui.app, &library, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let app = ui.app.clone_strong();
    let review = app.global::<PresetImportState>();

    run("library.open_folder", json!({ "path": fixtures })).expect("open folder");
    wait_for_grid(&mut ui, &library, 3);
    let ids = grid_ids(&library);
    let selected = || library.borrow().selected_id().cloned();
    ui.app.invoke_focus_current();
    ui.press_key(Key::Home);
    assert_eq!(selected().as_ref(), Some(&ids[0]));

    // And the preset import review that Import Presets… opens.
    run("preset_import.open", json!({ "path": presets })).expect("the review");
    crate::presets::pump_import(true);
    ui.render();
    assert!(review.get_open());
    ui.press_key(Key::Escape);
    assert!(!review.get_open(), "Esc closes the review");
    ui.render();
    ui.press_key(Key::RightArrow);
    assert_eq!(
        selected().as_ref(),
        Some(&ids[1]),
        "the arrow after the review"
    );

    run("preset_import.open", json!({ "path": presets })).expect("the review again");
    crate::presets::pump_import(true);
    ui.render();
    run("preset_import.close", Value::Null).expect("close the review");
    ui.render();
    ui.press_key(Key::RightArrow);
    assert_eq!(selected().as_ref(), Some(&ids[2]), "the arrow after Cancel");

    drop(installed);
    library.borrow_mut().shutdown();
    let _ = std::fs::remove_dir_all(&workspace);
}
