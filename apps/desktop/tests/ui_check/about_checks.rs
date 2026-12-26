use serde_json::json;
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, Model};

use super::{Harness, menu_item};
use crate::about;
use photo_workflow_desktop_ui::about::AboutPage;

#[test]
fn about_opens_from_the_menu_with_ordered_credits_and_licence() {
    let workspace = tempfile::tempdir().expect("About test workspace");
    let workspace = workspace.path();
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    let starter = std::env::var_os("LYSARKIV_FILM_PACK")
        .or_else(|| std::env::var_os("PHOTO_WORKFLOW_FILM_PACK"))
        .filter(|path| !path.is_empty());
    if let Some(starter) = &starter {
        let zip = workspace.join("starter-1.0.0.zip");
        std::fs::copy(starter, &zip).expect("copy starter pack");
        *ui.editor.films.borrow_mut() = crate::film::store::FilmStore::in_dir(workspace);
        ui.app.global::<crate::FilmState>().set_available(true);
        ui.editor
            .commands
            .execute("film.pack.install", &json!({"path": zip}))
            .expect("install starter film pack");
    }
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
    assert_eq!(dialog.get_page(), AboutPage::Overview);

    let press = |key: Key| {
        dialog
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        dialog
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    };
    press(Key::Tab);
    press(Key::Return);
    assert!(
        crate::clipboard::text(&ui.app)
            .unwrap()
            .contains(dialog.get_build_label().as_str())
    );
    press(Key::Tab);
    press(Key::Tab);
    press(Key::Return);
    assert_eq!(dialog.get_page(), AboutPage::Licence);

    ui.editor
        .commands
        .execute("app.about", &json!({"notices": true}))
        .expect("show acknowledgements via the legacy command option");
    assert_eq!(dialog.get_page(), AboutPage::Acknowledgements);
    assert!(!dialog.get_logo_visible());
    let sections = dialog.get_acknowledgements();
    let libraries = sections.row_data(5).expect("library section");
    let library_count: usize = libraries
        .rows
        .iter()
        .map(|row| row.details.lines().count())
        .sum();
    assert!(library_count > 0);
    assert_eq!(
        sections
            .iter()
            .map(|section| section.heading.to_string())
            .collect::<Vec<_>>(),
        [
            "Film look",
            "RAW decoding",
            "User interface",
            "Fonts and icons",
            "Database",
            &format!("Open-source libraries ({library_count})"),
        ],
    );
    let film = sections.row_data(0).unwrap().rows;
    assert_eq!(
        film.row_data(0).unwrap().name,
        "spektrafilm by Andrea Volpato"
    );
    if starter.is_some() {
        let pack = film.row_data(1).expect("installed pack");
        assert_eq!(pack.name, "Starter films");
        assert!(pack.details.contains("Kodak Portra 400"));
        assert!(
            pack.details
                .contains("Licence not confirmed; for your own use.")
        );
        assert!(pack.details.contains("CC-BY-SA-4.0"));
    } else {
        assert_eq!(film.row_count(), 1);
    }

    ui.editor
        .commands
        .execute("app.about", &json!({"page": "licence"}))
        .expect("show the licence");
    assert_eq!(dialog.get_page(), AboutPage::Licence);
    let licence = dialog.get_licence();
    assert!(
        licence
            .row_data(0)
            .unwrap()
            .rows
            .row_data(1)
            .unwrap()
            .summary
            .contains("GPL-3.0-or-later")
    );
    assert!(
        licence
            .row_data(1)
            .unwrap()
            .rows
            .row_data(0)
            .unwrap()
            .details
            .contains("GNU GENERAL PUBLIC LICENSE")
    );

    dialog.invoke_copy_page();
    assert!(
        crate::clipboard::text(&ui.app)
            .unwrap()
            .contains("GNU GENERAL PUBLIC LICENSE")
    );

    press(Key::Escape);
    assert!(about::window().is_none());
}
