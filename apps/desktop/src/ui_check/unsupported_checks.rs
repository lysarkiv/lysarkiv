//! Unsupported files on the real window, catalog and Library (#282): the
//! grid shows an unsupported file's embedded preview with a badge, the
//! Loupe and Develop open it read-only like an offline original, and File ▸
//! Export… leaves it out. The film scan is built here: a Nikon Scan `.nef`,
//! which the decoder refuses but whose picture it reads.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use catalog_sqlite::{IndexState, PhotoId};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model};

use super::{Harness, wait_for_grid};
use crate::control::widgets;
use crate::export;
use crate::library::{self, LibraryController};
use crate::{LibraryState, OfflineViewState, TileState, install_library};

const SCAN: &str = "ROLL1_1.nef";
const BLANK: &str = "blank.nef";
const ORIGINAL: &str = "pentax-k10d-iso100.pef";

/// Drains until `done` holds.
fn wait_until(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&Harness) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if done(ui) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn id_of(library: &RefCell<LibraryController>, name: &str) -> PhotoId {
    library
        .borrow()
        .photos()
        .iter()
        .find(|photo| photo.file_name == name)
        .map(|photo| photo.id.clone())
        .unwrap_or_else(|| panic!("no {name}"))
}

#[test]
fn unsupported_photos_show_their_preview_read_only() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        PathBuf::from("/tmp").join(format!("pwl282-unsupported-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("photos");
    std::fs::create_dir_all(&folder).expect("workspace");
    let (source, target) = (fixtures.join(ORIGINAL), folder.join(ORIGINAL));
    if std::fs::hard_link(&source, &target).is_err() {
        std::fs::copy(&source, &target).expect("copy fixture");
    }
    let scan =
        raw_loader::samples::film_scan_nef("Nikon", "Nikon SUPER COOLSCAN 5000 ED", 600, 400);
    std::fs::write(folder.join(SCAN), scan).expect("scan");
    std::fs::write(folder.join(BLANK), b"II*\0 nothing more").expect("blank");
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
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let view = app.global::<OfflineViewState>();

    run("library.open_folder", json!({ "path": folder })).expect("open folder");
    wait_for_grid(&mut ui, &library, 1);
    let (scan, blank) = (id_of(&library, SCAN), id_of(&library, BLANK));
    {
        let library = library.borrow();
        let photos = library.photos();
        let photo = |id: &PhotoId| *photos.iter().find(|photo| &photo.id == id).unwrap();
        assert_eq!(photo(&scan).index_state, IndexState::Unsupported);
        assert!(photo(&scan).thumbnail.is_some(), "the scan's picture");
        assert_ne!(photo(&blank).index_state, IndexState::Indexed);
        assert!(photo(&blank).thumbnail.is_none());
    }

    // The grid shows the scan's picture, marked; the blank file has none.
    wait_until(&mut ui, &library, "the scan's tile", |ui| {
        ui.app
            .global::<LibraryState>()
            .get_tiles()
            .iter()
            .any(|tile| tile.shown && tile.state == TileState::Unsupported && tile.has_image)
    });
    let tiles: Vec<_> = app
        .global::<LibraryState>()
        .get_tiles()
        .iter()
        .filter(|tile| tile.shown && tile.state == TileState::Unsupported)
        .collect();
    assert_eq!(tiles.len(), 2);
    let marked = tiles.iter().find(|tile| tile.has_image).expect("marked");
    assert!(
        widgets::find(&app, &format!("grid.{}.unsupported_badge", marked.index)).is_ok(),
        "the badge"
    );
    let bare = tiles.iter().find(|tile| !tile.has_image).expect("bare");
    assert!(widgets::find(&app, &format!("grid.{}.unsupported_badge", bare.index)).is_err());
    ui.snapshot("unsupported-1-grid");

    // The Loupe opens the scan read-only from its picture, with a chip.
    library.borrow_mut().select_id(&scan);
    run("view.loupe", Value::Null).expect("the Loupe opens an unsupported photo");
    ui.render();
    assert!(crate::loupe::active(&app));
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&scan));
    assert!(ui.editor.develop.is_offline(), "read-only, never decoded");
    assert!(view.get_active());
    assert_eq!(view.get_kind(), "preview");
    assert_eq!(view.get_chip(), "Not supported · embedded preview");
    assert!(widgets::find(&app, "loupe.offline_chip").is_ok());
    // Its thumbnail stands in until the loader reads the picture.
    assert!(app.get_standin_visible());
    ui.snapshot("unsupported-2-loupe");

    // Develop shows it too, with the reason and no way to edit.
    run("view.develop", Value::Null).expect("Develop opens read-only");
    ui.render();
    assert!(!crate::loupe::active(&app));
    assert!(widgets::find(&app, "develop.offline_notice").is_ok());
    let notice = view.get_notice().to_string();
    assert!(
        notice.contains(SCAN) && notice.contains("film scan") && notice.contains("not developed"),
        "{notice}"
    );
    assert!(!view.get_connectable());
    assert!(!app.get_controls_enabled());
    ui.snapshot("unsupported-3-develop");

    // File ▸ Export… leaves it out.
    let (jobs, left_out) = export::jobs(&app, &library, &ui.editor);
    assert!(jobs.is_empty());
    assert_eq!(left_out.offline_count(), 0);
    assert!(
        left_out.note().contains("not supported"),
        "{}",
        left_out.note()
    );

    // A file with nothing readable shows "No preview".
    run("view.grid", Value::Null).expect("the grid");
    ui.render();
    library.borrow_mut().select_id(&blank);
    run("view.loupe", Value::Null).expect("the Loupe");
    ui.render();
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&blank));
    assert_eq!(view.get_kind(), "none");
    assert_eq!(view.get_chip(), "Not supported · no preview");

    // From the grid, only the supported photo is exported.
    run("view.grid", Value::Null).expect("the grid");
    ui.render();
    run("library.select_all", Value::Null).expect("select all");
    let (jobs, left_out) = export::jobs(&app, &library, &ui.editor);
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].source.ends_with(ORIGINAL));
    assert!(
        left_out.note().contains("not supported"),
        "{}",
        left_out.note()
    );

    library.borrow_mut().shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
