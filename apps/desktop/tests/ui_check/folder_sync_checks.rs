//! Opening folders without adding photos (#399) on the real window,
//! catalog and Library: a parent of an added folder shows the photos
//! catalogued below it and adds nothing; an added folder is checked, its
//! new photos counted, and Sync Folder… adds them only through the import
//! review; with "Add new photos automatically when opening added folders"
//! on, opening the added folder adds them. Sync Folder… works on a folder
//! with nothing catalogued yet, and a photo moved inside an added folder
//! is proposed as a move when the folder is opened.

use std::cell::RefCell;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{Harness, click_id};
use crate::control::widgets;
use crate::library::{self, LibraryController};
use crate::{LibraryState, PreferencesState, install_library};

/// Drains until the Library has nothing to do and `done` holds.
fn wait_until(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&LibraryController) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        library.borrow_mut().drain();
        ui.render();
        {
            let library = library.borrow();
            if library.is_idle() && library.inspect_import()["running"].is_null() && done(&library)
            {
                return;
            }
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

/// All Photographs' count in CATALOG.
fn all_count(library: &LibraryController) -> Value {
    library.inspect_collections()["sidebar"]["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["key"] == "all")
        .expect("All Photographs")["count"]
        .clone()
}

/// The photos the grid shows.
fn shown(library: &LibraryController) -> usize {
    library.photos().len()
}

#[test]
fn opening_folders_adds_nothing_unless_synced_or_chosen() {
    require_raw_fixtures!([
        "pentax-k10d-iso100.pef",
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "fujifilm-x-pro2-iso500-compressed.raf"
    ]);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace = std::fs::canonicalize(std::env::temp_dir())
        .expect("temp")
        .join(format!("lysarkiv399-folder-sync-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    // Pictures/{loose.pef, 2026/first.raf}; 2026 is added.
    let pictures = workspace.join("Pictures");
    let added = pictures.join("2026");
    link(
        &fixtures.join("pentax-k10d-iso100.pef"),
        &pictures.join("loose.pef"),
    );
    link(
        &fixtures.join("fujifilm-gfx-50r-iso100-compressed.raf"),
        &added.join("first.raf"),
    );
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
    let commands = std::rc::Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let opened =
        |library: &RefCell<LibraryController>| library.borrow().inspect_folders()["opened"].clone();

    run("library.folder.add", json!({ "path": added })).expect("add 2026");
    wait_until(&mut ui, &library, "2026 added", |library| {
        all_count(library) == "1"
    });
    assert!(
        !app.global::<PreferencesState>().get_auto_add_folders(),
        "off by default"
    );

    // Clicking the parent shows what the catalog has below it, adds
    // nothing and does not become an added folder.
    run(
        "library.source",
        json!({ "kind": "folder", "path": pictures }),
    )
    .expect("show Pictures");
    wait_until(&mut ui, &library, "Pictures shown", |library| {
        shown(library) == 1
    });
    assert_eq!(opened(&library), "catalog");
    assert_eq!(all_count(&library.borrow()), "1", "loose.pef is not added");
    assert_eq!(
        library.borrow().inspect_folders()["folders"]["volumes"][0]["folders"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    ui.snapshot("folder-sync-1-parent");

    // A photo copied into the added folder is counted, not added.
    link(
        &fixtures.join("fujifilm-x-pro2-iso500-compressed.raf"),
        &added.join("second.raf"),
    );
    run("library.source", json!({ "kind": "folder", "path": added })).expect("show 2026");
    wait_until(&mut ui, &library, "2026 checked", |library| {
        library.inspect_folders()["uncatalogued"] == 1
    });
    assert_eq!(opened(&library), "check");
    assert_eq!(shown(&library.borrow()), 1);
    assert_eq!(all_count(&library.borrow()), "1");
    let status = app.global::<LibraryState>().get_status_label();
    assert!(
        status.contains("1 new photo not in the archive"),
        "{status}"
    );
    ui.snapshot("folder-sync-2-check");

    // Sync Folder… opens the import review; nothing is added until the
    // person confirms.
    run("library.folder.sync", json!({})).expect("Sync Folder…");
    wait_until(&mut ui, &library, "the review", |library| {
        let sheet = &library.inspect_import()["sheet"];
        sheet["open"] == true && sheet["listing"] == false && sheet["read"] == 2
    });
    let sheet = library.borrow().inspect_import()["sheet"].clone();
    assert_eq!(sheet["mode"], "add", "{sheet:#}");
    assert_eq!(
        (sheet["catalogued"].clone(), sheet["checked"].clone()),
        (json!(1), json!(1))
    );
    assert_eq!(
        all_count(&library.borrow()),
        "1",
        "nothing before confirming"
    );
    ui.snapshot("folder-sync-3-review");
    run("library.import.start", json!({})).expect("import");
    wait_until(&mut ui, &library, "the import", |library| {
        all_count(library) == "2"
    });

    // With the setting on, opening the added folder adds a new photo; the
    // parent still adds nothing.
    run("library.folder.auto_add", json!({ "enabled": true })).expect("auto add on");
    assert!(app.global::<PreferencesState>().get_auto_add_folders());
    let prefs = std::fs::read_to_string(catalog.with_extension("preferences")).expect("prefs");
    assert!(prefs.contains("folders.auto_add=on"), "{prefs}");
    link(
        &fixtures.join("pentax-k10d-iso100.pef"),
        &added.join("third.pef"),
    );
    run("library.source", json!({ "kind": "folder", "path": added })).expect("show 2026 again");
    wait_until(&mut ui, &library, "third.pef added", |library| {
        all_count(library) == "3" && shown(library) == 3
    });
    assert_eq!(opened(&library), "add");
    run(
        "library.source",
        json!({ "kind": "folder", "path": pictures }),
    )
    .expect("show Pictures again");
    wait_until(&mut ui, &library, "Pictures shown again", |library| {
        shown(library) == 3
    });
    assert_eq!(opened(&library), "catalog");
    assert_eq!(
        all_count(&library.borrow()),
        "3",
        "loose.pef is still not added"
    );

    // A folder with nothing catalogued offers Sync Folder… in its empty
    // state.
    let empty = workspace.join("Empty");
    link(
        &fixtures.join("pentax-k10d-iso100.pef"),
        &empty.join("x.pef"),
    );
    run("library.source", json!({ "kind": "folder", "path": empty })).expect("show Empty");
    wait_until(&mut ui, &library, "Empty shown", |library| {
        library.inspect_folders()["opened"] == "catalog" && shown(library) == 0
    });
    assert_eq!(all_count(&library.borrow()), "3");
    widgets::find(&app, "library.folder.sync").unwrap_or_else(|error| panic!("{error}"));
    // Clicking it opens the review on Empty, though FOLDERS has no row
    // for it yet.
    click_id(&mut ui, "library.folder.sync");
    wait_until(&mut ui, &library, "Empty's review", |library| {
        let sheet = &library.inspect_import()["sheet"];
        sheet["open"] == true && sheet["listing"] == false && sheet["read"] == 1
    });
    let sheet = library.borrow().inspect_import()["sheet"].clone();
    assert_eq!(sheet["source"], empty.display().to_string(), "{sheet:#}");
    assert_eq!(
        (sheet["mode"].clone(), sheet["checked"].clone()),
        (json!("add"), json!(1))
    );
    run("library.import.cancel", json!({})).expect("close the review");
    assert_eq!(all_count(&library.borrow()), "3", "nothing added");

    run("library.folder.auto_add", json!({})).expect("toggle off");
    assert!(!app.global::<PreferencesState>().get_auto_add_folders());

    // A photo moved inside the added folder is proposed as a move when the
    // folder is opened; a new photo beside it is still not added. The
    // background checks the Pictures clicks queued end first.
    wait_until(&mut ui, &library, "the background checks", |library| {
        library.inspect_folders()["scans"]
            .as_array()
            .is_some_and(Vec::is_empty)
    });
    link(&added.join("first.raf"), &added.join("Day 1/first.raf"));
    std::fs::remove_file(added.join("first.raf")).expect("move first.raf");
    link(
        &fixtures.join("pentax-k10d-iso100.pef"),
        &added.join("fourth.pef"),
    );
    run("library.source", json!({ "kind": "folder", "path": added })).expect("show 2026 again");
    wait_until(&mut ui, &library, "the move proposed", |library| {
        library.inspect_relink()["move_candidates"]
            .as_array()
            .is_some_and(|moves| moves.len() == 1)
    });
    assert_eq!(opened(&library), "check");
    assert_eq!(library.borrow().inspect_folders()["uncatalogued"], 1);
    let proposal = library.borrow().inspect_relink()["move_candidates"][0].clone();
    assert_eq!(proposal["photos"], 1, "{proposal}");
    assert_eq!(
        proposal["to_path"],
        added.join("Day 1").display().to_string(),
        "{proposal}"
    );
    let photos = catalog_sqlite::Library::open(&catalog)
        .expect("catalog")
        .all_photos(&Default::default())
        .expect("photos");
    assert!(
        photos.iter().all(|photo| photo.file_name != "fourth.pef"),
        "fourth.pef is not added"
    );
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
