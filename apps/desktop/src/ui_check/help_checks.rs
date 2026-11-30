//! The Help menu (#255) on the real window: the User Guide and Keyboard
//! Shortcuts (recorded, never opened under the checks) and the Command
//! Line Tool dialog, labelled and inside a 13" screen.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::Value;
use slint::ComponentHandle;

use super::{HEIGHT, Harness, WIDTH};
use crate::control::widgets;
use crate::library::{self, LibraryController};
use crate::{HelpState, install_library};

#[test]
fn the_help_menu_opens_the_guide_and_the_command_line_tool() {
    let workspace = std::env::temp_dir().join(format!("pwl255-help-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(&ui.app, Some(paths))));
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

    // The dialog: where pwl is (this test binary has none beside it),
    // the link Install makes, and Close.
    run("help.cli").expect("the dialog");
    let app = ui.app.clone_strong();
    let state = app.global::<HelpState>();
    assert!(state.get_cli_open());
    let report = inspect(&ui);
    assert_eq!(report["cli"]["open"], true);
    assert!(
        report["cli"]["link"]
            .as_str()
            .is_some_and(|link| link.ends_with(".local/bin/pwl")),
        "{report:#}"
    );
    ui.render();
    ui.snapshot("help-cli");
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    let inside = |ui: &Harness, width: f32, height: f32| {
        for id in ["help.cli.dialog", "help.cli.install", "help.cli.close"] {
            let (x, y, w, h) = widgets::find(&ui.app, id).expect(id).rect();
            assert!(
                x >= 0.0 && y >= 0.0 && x + w <= width + 0.5 && y + h <= height + 0.5,
                "{id} at {x} {y} {w} {h} is outside {width}x{height}"
            );
        }
    };
    inside(&ui, WIDTH as f32, HEIGHT as f32);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    inside(&ui, 1440.0, 891.0);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();
    if report["pwl"].is_null() {
        assert!(widgets::find(&ui.app, "help.cli.missing").is_ok());
        assert!(run("help.cli.install").is_err(), "no pwl to link");
    }
    run("help.cli.close").expect("close");
    assert!(!state.get_cli_open());

    drop(installed);
    library.borrow_mut().shutdown();
    let _ = std::fs::remove_dir_all(&workspace);
}
