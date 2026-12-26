use serde_json::json;
use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};

use super::{Harness, menu_item};
use crate::about;

#[test]
fn about_opens_from_the_menu_and_shows_build_and_notices() {
    let workspace = std::env::temp_dir().join(format!("pwl-about-ui-{}", std::process::id()));
    std::fs::create_dir(&workspace).expect("create About test workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    let paths = crate::library::LibraryPaths {
        catalog,
        cache_dir: workspace.join("cache"),
    };
    let library = super::test_library(&ui, paths);
    let _installed = crate::install_library(&ui.app, &library, &ui.editor);
    let (at, _) = menu_item(&mut ui, "Lysarkiv", "About Lysarkiv");
    ui.click(at.x, at.y);
    let dialog = about::window().expect("About opened");
    assert!(dialog.get_logo_visible());
    assert_eq!(dialog.get_version().as_str(), env!("CARGO_PKG_VERSION"));
    assert!(!dialog.get_build().is_empty());
    assert!(!dialog.get_showing_notices());

    ui.editor
        .commands
        .execute("app.about", &json!({"notices": true}))
        .expect("show About notices");
    assert!(dialog.get_showing_notices());
    assert!(!dialog.get_logo_visible());
    let notices = dialog.get_notices();
    for notice in [
        "Inter — SIL Open Font License 1.1",
        "Phosphor Icons — MIT",
        "slint v",
        "rawler v",
        "LGPL-2.1",
        "spektrafilm by Andrea Volpato",
    ] {
        assert!(notices.contains(notice), "missing {notice}");
    }

    dialog.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    assert!(dialog.get_logo_visible());
    dialog.window().dispatch_event(WindowEvent::CloseRequested);
    assert!(about::window().is_none());
    std::fs::remove_dir_all(&workspace).expect("remove About test workspace");
}
