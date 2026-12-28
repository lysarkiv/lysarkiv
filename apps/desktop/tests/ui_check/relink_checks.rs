//! Missing photos and relinking (#227 step 4) on the real window, catalog
//! and Library, in a typical workflow: a folder is rsynced from the local
//! disk to a NAS (a temporary folder stands in for the share), moves the local
//! copy to the Trash, and one click on the banner's Review… and one on
//! Relink point the catalog at the NAS copy, keeping every photo's id and
//! work. A copy of one photo kept elsewhere on the share all along is
//! offered as another destination, not proposed. Also Find Missing
//! Folder… to a renamed folder that is not
//! catalogued, Missing Photos, Remove from Catalog… and undo. The plan's
//! and the catalog's own logic are checked in `library-index` and
//! `catalog-sqlite`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use catalog_sqlite::{Flag, Library, PhotoId};
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{HEIGHT, Harness, WIDTH, click_id};
use crate::commands::CommandError;
use crate::control::widgets;
use crate::library::{self, LibraryController};
use crate::{CollectionState, LibraryState, install_library};

/// Drains until `done` holds.
fn wait_until(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&LibraryController) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if done(&library.borrow()) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: {}",
            library.borrow().inspect_relink()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn link(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().expect("parent")).expect("folder");
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).expect("copy fixture");
    }
}

/// What rsync does here: a byte copy of every file under `from`.
fn rsync(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("destination");
    for entry in std::fs::read_dir(from).expect("list") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            rsync(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

fn rows(library: &LibraryController) -> Vec<Value> {
    library.inspect_collections()["sidebar"]["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn row(library: &LibraryController, key: &str) -> Option<Value> {
    rows(library).into_iter().find(|row| row["key"] == key)
}

fn folder_row(library: &LibraryController, name: &str) -> Option<Value> {
    rows(library)
        .into_iter()
        .find(|row| row["kind"] == "folder" && row["name"] == name)
}

fn row_index(library: &LibraryController, key: &str) -> i32 {
    let index = rows(library)
        .iter()
        .position(|row| row["key"] == key)
        .unwrap_or_else(|| panic!("no row {key}"));
    i32::try_from(index).expect("index")
}

/// Sync Folder… on `folder` (#399), then Import in its review: its new
/// photos come in.
fn sync_new(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    run: &dyn Fn(&str, Value) -> Result<(), CommandError>,
    folder: &Path,
) {
    let shown = library.borrow().inspect_collections()["source"].clone();
    run("library.folder.sync", json!({ "folder": folder })).expect("Sync Folder…");
    wait_until(ui, library, "the review", |library| {
        let report = library.inspect_import();
        report["sheet"]["open"] == true && report["sheet"]["listing"] == false
    });
    run("library.import.start", json!({})).expect("Import");
    wait_until(ui, library, "the import", |library| {
        library.inspect_import()["running"].is_null()
    });
    // The import shows Previous Import; go back to the folder shown before.
    if shown["kind"] == "folder" {
        run(
            "library.source",
            json!({ "kind": "folder", "path": shown["path"] }),
        )
        .expect("back to the folder");
    }
}

/// No walk running and nothing being indexed.
fn settled(library: &LibraryController) -> bool {
    library.is_idle()
        && library.inspect_folders()["scans"]
            .as_array()
            .is_some_and(Vec::is_empty)
        && rows(library).iter().all(|row| row["busy"] == false)
}

fn all_count(library: &LibraryController) -> String {
    row(library, "all")
        .and_then(|row| row["count"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn photo_named<'a>(catalog: &'a [catalog_sqlite::LibraryPhoto], name: &str) -> &'a PhotoId {
    &catalog
        .iter()
        .find(|photo| photo.file_name == name)
        .unwrap_or_else(|| panic!("no {name}"))
        .id
}

#[test]
fn rsync_trash_and_one_click_relink_keep_ids_and_work() {
    require_raw_fixtures!([
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "pentax-k10d-iso100.pef"
    ]);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace = std::fs::canonicalize(std::env::temp_dir())
        .expect("temp")
        .join(format!("lysarkiv227s4-relink-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    // The local disk: Pictures/2024/{Rome/{gfx, x-pro2, day 2/k10d}, Oslo/oslo}.
    let pictures = workspace.join("local/Pictures");
    let (rome, oslo) = (pictures.join("2024/Rome"), pictures.join("2024/Oslo"));
    link(
        &fixtures.join("fujifilm-gfx-50r-iso100-compressed.raf"),
        &rome.join("gfx.raf"),
    );
    link(
        &fixtures.join("fujifilm-x-pro2-iso500-compressed.raf"),
        &rome.join("x-pro2.raf"),
    );
    link(
        &fixtures.join("pentax-k10d-iso100.pef"),
        &rome.join("day 2/k10d.pef"),
    );
    link(
        &fixtures.join("pentax-k10d-iso100.pef"),
        &oslo.join("oslo.pef"),
    );
    // The share, already holding last year's trip and a copy of Rome's
    // x-pro2.raf among the selects.
    let nas = workspace.join("nas");
    link(
        &fixtures.join("fujifilm-x-pro2-iso500-compressed.raf"),
        &nas.join("2023/Paris/paris.raf"),
    );
    let selects = nas.join("Selects");
    link(
        &fixtures.join("fujifilm-x-pro2-iso500-compressed.raf"),
        &selects.join("x-pro2.raf"),
    );
    let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
    let catalog_path = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog_path.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog_path);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let sidebar = app.global::<CollectionState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let relink = |library: &RefCell<LibraryController>| library.borrow().inspect_relink();

    for id in [
        "library.relink.folder",
        "library.relink.photos",
        "library.relink.review",
        "library.relink.dismiss",
        "library.relink.confirm",
        "library.relink.cancel",
        "library.relink.conflicts",
        "library.folder.remove",
    ] {
        assert!(
            commands
                .describe()
                .as_array()
                .expect("list")
                .iter()
                .any(|command| command["id"] == id),
            "{id}"
        );
    }

    // Pictures is catalogued and culled: gfx picked and in the Quick
    // Collection, x-pro2 rated.
    run("library.open_folder", json!({ "path": pictures })).expect("open Pictures");
    super::wait_for_grid(&mut ui, &library, 4);
    let select = |library: &RefCell<LibraryController>, name: &str| {
        let index = library
            .borrow()
            .photos()
            .iter()
            .position(|photo| photo.file_name() == name)
            .unwrap_or_else(|| panic!("no {name}"));
        library.borrow_mut().select_index(index);
    };
    select(&library, "gfx.raf");
    run("cull.flag", json!({ "flag": "pick" })).expect("pick");
    run("library.collection.toggle", json!({})).expect("B");
    select(&library, "x-pro2.raf");
    run("cull.rate", json!({ "stars": 3 })).expect("rate");
    run("library.folder.add", json!({ "path": nas })).expect("catalogue the share");
    wait_until(&mut ui, &library, "the share catalogued", |library| {
        settled(library) && all_count(library) == "6"
    });
    let before = Library::open(&catalog_path)
        .expect("catalog")
        .all_photos(&Default::default())
        .expect("photos");
    let (gfx, xpro2) = (
        photo_named(&before, "gfx.raf").clone(),
        photo_named(&before, "x-pro2.raf").clone(),
    );
    assert_eq!(relink(&library)["missing"], 0);
    assert!(widgets::find(&app, "relink.banner").is_err());

    // rsync to the share, then the local folder to the Trash.
    let nas_rome = nas.join("2024/Rome");
    rsync(&rome, &nas_rome);
    std::fs::create_dir_all(workspace.join("Trash")).expect("Trash");
    std::fs::rename(&rome, workspace.join("Trash/Rome")).expect("trash Rome");

    // Sync Folder… on the share brings the copies in as new photos once
    // its review is confirmed; checking the local folder finds Rome gone.
    // A move is proposed, never applied.
    sync_new(&mut ui, &library, &run, &nas);
    wait_until(&mut ui, &library, "the copies registered", |library| {
        settled(library) && all_count(library) == "9"
    });
    run(
        "library.folder.sync",
        json!({ "folder": pictures, "check": true }),
    )
    .expect("check Pictures");
    wait_until(&mut ui, &library, "Rome missing and a move", |library| {
        settled(library)
            && library.inspect_relink()["missing"] == 3
            && library.inspect_relink()["move_candidates"]
                .as_array()
                .is_some_and(|moves| moves.len() == 1)
    });
    let report = relink(&library);
    let proposal = &report["move_candidates"][0];
    assert_eq!(proposal["photos"], 3, "{report}");
    assert_eq!(
        proposal["from_path"],
        canonical(&pictures).join("2024/Rome").display().to_string()
    );
    assert_eq!(
        proposal["to_path"],
        canonical(&nas_rome).display().to_string()
    );
    assert!(
        proposal["to"]
            .as_str()
            .expect("to")
            .ends_with("nas ▸ 2024 ▸ Rome"),
        "{proposal}"
    );
    // The selects' copy of x-pro2.raf does not split the move: it is
    // offered as another destination.
    assert_eq!(
        proposal["alternatives"],
        json!([{
            "to": proposal["alternatives"][0]["to"],
            "to_path": canonical(&selects).display().to_string(),
            "photos": 1,
        }]),
        "{proposal}"
    );
    assert_eq!(
        row(&library.borrow(), "missing").expect("Missing Photos")["count"],
        "3"
    );
    let year = folder_row(&library.borrow(), "2024").expect("2024");
    assert_eq!(year["badge"], "3 missing", "{year}");
    run(
        "library.sidebar",
        json!({ "section": year["key"], "expanded": true }),
    )
    .expect("open 2024");
    let rome_row = folder_row(&library.borrow(), "Rome").expect("Rome");
    assert_eq!(rome_row["badge"], "3 missing", "{rome_row}");
    assert!(
        state.get_status_label().contains("1 move to review"),
        "{}",
        state.get_status_label()
    );
    widgets::find(&app, "relink.banner").expect("the banner");
    let banner = widgets::find(&app, "relink.banner.text").expect("banner text");
    assert!(
        banner
            .label
            .as_deref()
            .is_some_and(|text| text.starts_with("Rome moved to ")
                && text.contains("Copies also in ")
                && text.ends_with("nas ▸ Selects.")),
        "{:?}",
        banner.label
    );
    // The move's photos are still where they were, with their work.
    let catalog = Library::open(&catalog_path).expect("catalog");
    assert_eq!(
        catalog
            .photo(&gfx)
            .expect("read")
            .expect("gfx")
            .culling
            .flag,
        Flag::Picked
    );
    ui.snapshot("relink-1-banner");

    // Review… plans on a background thread: everything matches.
    click_id(&mut ui, "relink.banner.review");
    wait_until(&mut ui, &library, "the plan", |library| {
        library.inspect_relink()["relink"]["phase"] == "ready"
    });
    let plan = relink(&library)["relink"].clone();
    assert_eq!(plan["found"], 3, "{plan}");
    assert_eq!(plan["by_name"], 0);
    assert_eq!(plan["not_found"], 0);
    assert_eq!(plan["differs"], json!([]));
    assert_eq!(plan["conflicts"], 0);
    assert_eq!(plan["merges"], 3, "the copies' new rows merge away");
    assert_eq!(plan["confirm"], 3);
    assert_eq!(plan["title"], "Relink \"Rome\"");
    let confirm = widgets::find(&app, "relink.confirm").expect("Relink");
    assert_eq!(confirm.label.as_deref(), Some("Relink 3"));
    // To offers the selects too; choosing them plans again, there.
    assert_eq!(plan["chosen"], 0);
    let destinations = plan["destinations"].as_array().expect("destinations");
    assert_eq!(destinations.len(), 2, "{plan}");
    assert!(
        destinations[1]
            .as_str()
            .is_some_and(|label| label.ends_with("nas ▸ Selects (1 photo)")),
        "{plan}"
    );
    widgets::find(&app, "relink.destination").expect("the To choice");
    run(
        "library.relink.review",
        json!({ "index": 0, "destination": 1 }),
    )
    .expect("the selects instead");
    wait_until(&mut ui, &library, "the selects' plan", |library| {
        library.inspect_relink()["relink"]["phase"] == "ready"
    });
    let other = relink(&library)["relink"].clone();
    assert_eq!(other["chosen"], 1, "{other}");
    assert_eq!(
        other["destination"],
        canonical(&selects).display().to_string()
    );
    assert_eq!(other["found"], 1, "{other}");
    assert_eq!(other["not_found"], 2, "{other}");
    run(
        "library.relink.review",
        json!({ "index": 0, "destination": 0 }),
    )
    .expect("back to the move's own");
    wait_until(&mut ui, &library, "the plan again", |library| {
        library.inspect_relink()["relink"]["phase"] == "ready"
    });
    assert_eq!(relink(&library)["relink"]["found"], 3);
    for id in ["relink", "relink.row.found", "relink.cancel", "relink.note"] {
        widgets::find(&app, id).unwrap_or_else(|error| panic!("{error}"));
    }
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.snapshot("relink-2-plan");
    // It fits a 13" window. (The software renderer's buffer stays the
    // harness's size, so this reads the layout without drawing it.)
    app.window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for id in ["relink", "relink.confirm", "relink.cancel"] {
        let (x, y, width, height) = widgets::find(&app, id).expect(id).rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + width <= 1440.0 && y + height <= 891.0,
            "{id} at {:?}",
            (x, y, width, height)
        );
    }
    app.window()
        .set_size(slint::PhysicalSize::new(WIDTH, HEIGHT));

    // One click: Rome now lives on the share, ids and work kept.
    click_id(&mut ui, "relink.confirm");
    wait_until(&mut ui, &library, "the relink", |library| {
        let report = library.inspect_relink();
        report["relink"]["open"] == false && report["last_relink"]["relinked"] == 3
    });
    let report = relink(&library);
    assert_eq!(report["last_relink"]["merged"], 3, "{report}");
    assert_eq!(report["missing"], 0);
    assert_eq!(report["move_candidates"], json!([]));
    assert!(row(&library.borrow(), "missing").is_none());
    assert!(widgets::find(&app, "relink.banner").is_err());
    assert_eq!(all_count(&library.borrow()), "6");
    let gfx_now = catalog.photo(&gfx).expect("read").expect("gfx kept its id");
    assert_eq!(gfx_now.path, canonical(&nas_rome).join("gfx.raf"));
    assert_eq!(gfx_now.culling.flag, Flag::Picked);
    assert_eq!(
        catalog
            .photo(&xpro2)
            .expect("read")
            .expect("x-pro2")
            .culling
            .rating,
        3
    );
    let quick = library.borrow().quick_collection().expect("quick");
    assert!(
        catalog
            .collection_members(quick)
            .expect("members")
            .contains(&gfx)
    );
    assert!(state.get_status_label().contains("Relink (3 Photos)"));
    assert!(
        rows(&library.borrow()).iter().all(|row| !row["badge"]
            .as_str()
            .unwrap_or_default()
            .contains("missing")),
        "no missing badge is left"
    );

    // Undo puts Rome back where it was, missing, with the proposal; redo
    // relinks again.
    run("library.undo", json!({})).expect("undo");
    wait_until(&mut ui, &library, "the undo", |library| {
        library.inspect_relink()["missing"] == 3 && all_count(library) == "9"
    });
    assert_eq!(
        catalog.photo(&gfx).expect("read").expect("gfx").path,
        canonical(&pictures).join("2024/Rome/gfx.raf")
    );
    run("library.redo", json!({})).expect("redo");
    wait_until(&mut ui, &library, "the redo", |library| {
        library.inspect_relink()["missing"] == 0 && all_count(library) == "6"
    });
    assert_eq!(
        catalog.photo(&gfx).expect("read").expect("gfx").path,
        canonical(&nas_rome).join("gfx.raf")
    );

    // Find Missing Folder…: Oslo went to a renamed folder that is not
    // catalogued. No move is proposed; the plan is the same, and the new
    // folder becomes catalogued.
    let elsewhere = workspace.join("elsewhere/Oslo trip");
    rsync(&oslo, &elsewhere);
    std::fs::rename(&oslo, workspace.join("Trash/Oslo")).expect("trash Oslo");
    run(
        "library.folder.sync",
        json!({ "folder": pictures, "check": true }),
    )
    .expect("check Pictures");
    wait_until(&mut ui, &library, "Oslo missing", |library| {
        settled(library) && library.inspect_relink()["missing"] == 1
    });
    assert_eq!(relink(&library)["move_candidates"], json!([]));
    let oslo_row = folder_row(&library.borrow(), "Oslo").expect("Oslo");
    assert_eq!(oslo_row["badge"], "1 missing", "{oslo_row}");
    run(
        "library.relink.folder",
        json!({ "folder": canonical(&pictures).join("2024/Oslo"), "to": elsewhere, "apply": true }),
    )
    .expect("Find Missing Folder…");
    wait_until(&mut ui, &library, "Oslo relinked", |library| {
        let report = library.inspect_relink();
        report["relink"]["open"] == false && report["last_relink"]["relinked"] == 1
    });
    assert_eq!(
        relink(&library)["last_relink"]["catalogued"],
        canonical(&elsewhere).display().to_string()
    );
    assert!(folder_row(&library.borrow(), "Oslo trip").is_some());
    assert_eq!(relink(&library)["missing"], 0);

    // Missing Photos and Remove from Catalog…: a photo deleted on purpose.
    link(
        &fixtures.join("pentax-k10d-iso100.pef"),
        &pictures.join("2022/gone.pef"),
    );
    sync_new(&mut ui, &library, &run, &pictures);
    wait_until(&mut ui, &library, "gone.pef registered", |library| {
        settled(library) && all_count(library) == "7"
    });
    std::fs::remove_file(pictures.join("2022/gone.pef")).expect("delete");
    run(
        "library.folder.sync",
        json!({ "folder": pictures, "check": true }),
    )
    .expect("check");
    wait_until(&mut ui, &library, "gone.pef missing", |library| {
        settled(library) && library.inspect_relink()["missing"] == 1
    });
    click_id(&mut ui, "sidebar.missing");
    wait_until(&mut ui, &library, "Missing Photos shown", |library| {
        library.is_idle() && library.photos().len() == 1
    });
    assert_eq!(
        library.borrow().inspect_collections()["source"]["kind"],
        "missing"
    );
    assert_eq!(state.get_source_label(), "Missing Photos");
    ui.snapshot("relink-3-missing");
    let missing_index = row_index(&library.borrow(), "missing");
    sidebar.invoke_row_action(missing_index, "remove".into());
    let report = library.borrow().inspect_collections();
    assert_eq!(report["collection_dialog"], "remove");
    assert_eq!(report["removal"]["photos"], 1);
    assert!(
        report["removal"]["note"]
            .as_str()
            .expect("note")
            .contains("The files stay on disk"),
        "{report}"
    );
    ui.snapshot("relink-4-remove");
    sidebar.invoke_dialog_confirm();
    ui.render();
    assert_eq!(relink(&library)["missing"], 0);
    assert!(row(&library.borrow(), "missing").is_none());
    assert_eq!(all_count(&library.borrow()), "6");
    run("library.undo", json!({})).expect("undo the removal");
    ui.render();
    assert_eq!(relink(&library)["missing"], 1);
    assert_eq!(all_count(&library.borrow()), "7");
    assert_eq!(
        row(&library.borrow(), "missing").expect("back")["count"],
        "1"
    );

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
