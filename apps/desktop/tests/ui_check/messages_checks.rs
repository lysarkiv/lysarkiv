//! The Library header's messages (#411): no folder name, short counts
//! that never run off a narrow window, a folder that can't be read as a
//! message with its reason that can be dismissed, and another app's
//! library (a macOS package) skipped without one.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{Harness, click_widget, popup_item, wait_for_grid};
use crate::control::widgets;
use crate::library::{self, LibraryController};
use crate::{LibraryState, install_library};

fn messages(library: &LibraryController) -> Vec<Value> {
    library
        .inspect_messages()
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[test]
fn an_unreadable_folder_is_a_message_and_a_package_is_skipped() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv411-messages-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let trip = workspace.join("Trip");
    let locked = trip.join("Locked");
    let package = trip.join("Photos Library.photoslibrary").join("originals");
    for folder in [&trip, &locked, &package] {
        std::fs::create_dir_all(folder).expect("folder");
    }
    let fixture = fixtures.join("pentax-k10d-iso100.pef");
    for to in [
        trip.join("a.pef"),
        locked.join("b.pef"),
        package.join("c.pef"),
    ] {
        std::fs::copy(&fixture, to).expect("copy fixture");
    }
    let lock = |mode| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode));
    lock(0o000).expect("lock");

    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let commands = std::rc::Rc::clone(&ui.editor.commands);
    commands
        .execute("library.open_folder", &json!({ "path": trip }))
        .expect("open Trip");
    wait_for_grid(&mut ui, &library, 1);

    let found = messages(&library.borrow());
    assert_eq!(found.len(), 1, "{found:#?}");
    let message = &found[0];
    assert!(
        message["detail"].as_str().unwrap().ends_with("Trip/Locked"),
        "{message}"
    );
    let text = |field: &str| message[field].as_str().unwrap_or_default().to_owned();
    assert!(
        text("title").contains("couldn't") || text("title").contains("isn't allowed"),
        "a plain reason: {message}"
    );
    assert!(!text("hint").is_empty(), "a hint: {message}");
    assert!(!message.to_string().contains("os error"), "{message}");
    let label = ui
        .app
        .global::<LibraryState>()
        .get_status_label()
        .to_string();
    assert_eq!(label, "1 photo", "short counts only");
    assert!(!label.contains("Trip"), "no folder name");
    let button = widgets::find(&ui.app, "header.messages").expect("messages button");
    assert_eq!(button.to_json()["description"], "1 message");

    // Narrow, the counts give way and nothing runs off.
    ui.resize(640, 600);
    let width = ui
        .app
        .window()
        .size()
        .to_logical(ui.app.window().scale_factor())
        .width;
    let (x, _, w, _) = widgets::find(&ui.app, "header.messages")
        .expect("messages button")
        .rect();
    assert!(
        x + w <= width + 0.5,
        "the button ends at {} in {width}",
        x + w
    );

    click_widget(&mut ui, "header.messages");
    let (dismiss, _) = popup_item(&ui, "Dismiss").expect("the list's Dismiss");
    ui.click(dismiss.x, dismiss.y);
    ui.render();
    library.borrow_mut().drain();
    ui.render();
    assert!(messages(&library.borrow()).is_empty());
    assert!(widgets::find(&ui.app, "header.messages").is_err());

    // Read again, a dismissed folder stays dismissed.
    commands
        .execute("library.open_folder", &json!({ "path": trip }))
        .expect("open Trip again");
    wait_for_grid(&mut ui, &library, 1);
    assert!(messages(&library.borrow()).is_empty());

    lock(0o755).expect("unlock");
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
