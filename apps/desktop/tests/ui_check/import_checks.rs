//! File ▸ Import Photos… (#305) on the real window, catalog and Library:
//! the sheet lists a card's photos by day with their thumbnails, skips
//! videos and other files, adds only the checked photos where they are,
//! shows them as CATALOG ▸ Previous Import, and dims and refuses what is
//! already catalogued when the card is listed again. Copy copies the
//! checked photos and their sidecars into a temporary destination,
//! verified and never over a file, catalogues the copies, and knows them
//! as already imported the next time. The sources are never touched.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};
use slint::ComponentHandle;
use slint::platform::{Key, PointerEventButton};

use super::{Harness, place_fixture};
use crate::control::widgets;
use crate::library::{self, LibraryController};
use crate::{ImportState, LibraryState, install_library};

/// Drains until `done` holds.
fn wait_until(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&Value) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        library.borrow_mut().drain();
        ui.render();
        let report = library.borrow().inspect_import();
        if done(&report) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: {report:#}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn rows(library: &LibraryController) -> Vec<Value> {
    library.inspect_collections()["sidebar"]["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Every source file's size and modification time.
fn stamps(paths: &[PathBuf]) -> Vec<(u64, SystemTime)> {
    paths
        .iter()
        .map(|path| {
            let metadata = std::fs::metadata(path).expect("source");
            (metadata.len(), metadata.modified().expect("modified"))
        })
        .collect()
}

fn click(ui: &mut Harness, id: &str) {
    let widget = widgets::find(&ui.app, id).unwrap_or_else(|error| panic!("{id}: {error}"));
    for (delay, event) in widgets::click(widget.point(0.5, 0.5), PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    ui.render();
}

/// Drains until the Library has nothing to do.
fn wait_idle(ui: &mut Harness, library: &RefCell<LibraryController>, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if library.borrow().is_idle() && library.borrow().inspect_import()["running"].is_null() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// All Photographs' count in CATALOG.
fn all_count(library: &LibraryController) -> Value {
    rows(library)
        .into_iter()
        .find(|row| row["key"] == "all")
        .expect("All Photographs")["count"]
        .clone()
}

fn candidate<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["sheet"]["candidates"]
        .as_array()
        .expect("candidates")
        .iter()
        .find(|candidate| candidate["name"] == name)
        .unwrap_or_else(|| panic!("no candidate {name}"))
}

#[test]
fn import_sheet_adds_the_checked_photos_and_shows_previous_import() {
    require_raw_fixtures!([
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "pentax-k10d-iso100.pef"
    ]);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace = std::fs::canonicalize(std::env::temp_dir())
        .expect("temp")
        .join(format!("lysarkiv305-import-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    // A card: DCIM/100TEST with three photos, a clip and a note.
    let card = workspace.join("CARD");
    let dcim = card.join("DCIM/100TEST");
    std::fs::create_dir_all(&dcim).expect("card");
    let names = [
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "pentax-k10d-iso100.pef",
    ];
    let sources: Vec<PathBuf> = names.iter().map(|name| dcim.join(name)).collect();
    for (name, path) in names.iter().zip(&sources) {
        place_fixture(&fixtures.join(name), path).expect("fixture");
    }
    std::fs::write(dcim.join("CLIP0001.MOV"), b"not really a clip").expect("clip");
    std::fs::write(card.join("NOTES.TXT"), b"a note").expect("note");
    let before = stamps(&sources);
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
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);

    // The menus offer Import Photos… (Shift-Cmd-I) and no longer Open
    // Folder…, Open Recent or Add Folder to Catalog….
    let described = commands.describe();
    let described = described.as_array().expect("commands");
    let command = |id: &str| described.iter().find(|command| command["id"] == id);
    assert_eq!(
        command("library.import.open").expect("import")["menu"],
        "File"
    );
    assert!(command("library.open_recent").is_none());
    for id in ["library.open_folder", "library.folder.add"] {
        assert!(
            command(id).expect(id)["menu"].is_null(),
            "{id} is not on a menu"
        );
    }
    assert!(library.borrow().previous_import().is_none());
    assert!(
        rows(&library.borrow())
            .iter()
            .all(|row| row["kind"] != "import")
    );
    run("library.source", json!({"kind": "all"})).unwrap();

    // FOLDERS' + opens the sheet.
    click(&mut ui, "sidebar.add.section.folders");
    library.borrow_mut().drain();
    assert_eq!(library.borrow().inspect_import()["sheet"]["open"], true);
    run("library.import.cancel", json!({})).expect("close the sheet");
    assert_eq!(library.borrow().inspect_import()["sheet"]["open"], false);

    // The card is listed: three photos by day, the clip and the note
    // skipped, every photo checked.
    run("library.import.open", json!({ "path": card })).expect("open the sheet");
    wait_until(&mut ui, &library, "the listing", |report| {
        report["sheet"]["listing"] == false && report["sheet"]["read"] == 3
    });
    let report = library.borrow().inspect_import();
    let sheet = &report["sheet"];
    assert_eq!(sheet["count"], 3, "{report:#}");
    assert_eq!(sheet["checked"], 3);
    assert_eq!(sheet["catalogued"], 0);
    assert_eq!(sheet["skipped"]["videos"], 1);
    assert_eq!(sheet["skipped"]["others"], 1);
    assert_eq!(sheet["resolved"], card.display().to_string());
    let chosen = sheet["sources"]
        .as_array()
        .expect("sources")
        .iter()
        .find(|source| source["path"] == card.display().to_string())
        .expect("FROM shows the card");
    assert_eq!(chosen["kind"], "folder");
    let summary = sheet["summary"].as_str().expect("summary");
    assert!(summary.starts_with("3 photos, "), "{summary}");
    assert!(
        summary.ends_with("1 video and 1 other file skipped"),
        "{summary}"
    );
    assert!(sheet["thumbnails"].as_u64() >= Some(1), "{report:#}");
    assert!(!sheet["days"].as_array().expect("days").is_empty());
    assert_eq!(sheet["mode"], "add");
    let state = app.global::<ImportState>();
    assert!(
        state.get_adopt_file_culling(),
        "file adoption starts checked"
    );
    click(&mut ui, "import.file_culling");
    assert!(!state.get_adopt_file_culling());
    assert_eq!(
        library.borrow().inspect_import()["sheet"]["adopt_file_culling"],
        false
    );
    run("library.import.file_culling", json!({"on": true})).expect("restore option");
    assert!(state.get_adopt_file_culling());
    assert!(state.get_can_start());
    assert_eq!(state.get_start_label(), "Add 3 Photos");
    assert!(state.get_copy_available());
    for id in [
        "import",
        "import.title",
        "import.choose",
        "import.subfolders",
        "import.summary",
        "import.check_all",
        "import.uncheck_all",
        "import.grid",
        "import.tile.0",
        "import.tile.2",
        "import.mode.add",
        "import.mode.copy",
        "import.cancel",
        "import.start",
    ] {
        widgets::find(&app, id).unwrap_or_else(|error| panic!("{error}"));
    }
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.snapshot("import-1-sheet");

    // Uncheck All, Check All, then leave the Pentax out.
    run("library.import.check", json!({ "all": false })).expect("uncheck all");
    assert!(!app.global::<ImportState>().get_can_start());
    run("library.import.check", json!({ "all": true })).expect("check all");
    let pentax = candidate(&library.borrow().inspect_import(), "pentax-k10d-iso100.pef")["index"]
        .as_u64()
        .expect("index");
    run(
        "library.import.check",
        json!({ "index": pentax, "checked": false }),
    )
    .expect("uncheck the Pentax");
    assert_eq!(library.borrow().inspect_import()["sheet"]["checked"], 2);
    assert_eq!(state.get_start_label(), "Add 2 Photos");

    // Add 2 Photos: the sheet closes, the grid shows Previous Import.
    run("library.import.start", json!({})).expect("import");
    assert_eq!(library.borrow().inspect_import()["sheet"]["open"], false);
    wait_until(&mut ui, &library, "the import", |report| {
        report["running"].is_null() && report["previous_import"]["photos"] == 2
    });
    let report = library.borrow().inspect_import();
    assert_eq!(report["previous_import"]["mode"], "add", "{report:#}");
    assert_eq!(report["previous_import"]["finished"], true);
    assert_eq!(report["last"]["added"], 2);
    let collections = library.borrow().inspect_collections();
    assert_eq!(collections["source"]["kind"], "import", "{collections:#}");
    assert_eq!(collections["source"]["photos"], 2);
    run("library.back", json!({})).unwrap();
    assert_eq!(library.borrow().source(), Some(&library::Source::All));
    run("library.forward", json!({})).unwrap();
    assert!(
        matches!(library.borrow().source(), Some(library::Source::Import(_))),
        "Forward returns to Previous Import"
    );
    let previous = rows(&library.borrow())
        .into_iter()
        .find(|row| row["kind"] == "import")
        .expect("Previous Import in CATALOG");
    assert_eq!(previous["name"], "Previous Import");
    assert_eq!(previous["current"], true);
    widgets::find(&app, "import.status").expect("the import bar");
    ui.snapshot("import-2-previous");
    run("library.import.dismiss", json!({})).expect("dismiss");
    assert!(widgets::find(&app, "import.status").is_err());

    // Showing the card's folder checks it and adds nothing (#399): the
    // Pentax left unchecked stays out of the catalog.
    run(
        "library.source",
        json!({ "kind": "folder", "path": std::fs::canonicalize(&card).expect("card") }),
    )
    .expect("show the card's folder");
    wait_idle(&mut ui, &library, "the folder's check");
    assert_eq!(library.borrow().inspect_folders()["opened"], "check");
    assert_eq!(all_count(&library.borrow()), "2", "after a check");
    let status = app.global::<LibraryState>().get_status_label();
    assert!(
        status.contains("1 photo left out by an earlier import"),
        "{status}"
    );

    // Sync Folder… shows the card in the import review, in Add with its
    // subfolders, and adds nothing by itself: the two are dimmed and
    // cannot be checked, the Pentax starts unchecked as left out before;
    // Esc closes the sheet.
    run(
        "library.folder.sync",
        json!({ "folder": std::fs::canonicalize(&card).expect("card") }),
    )
    .expect("Sync Folder…");
    wait_until(&mut ui, &library, "the second listing", |report| {
        report["sheet"]["listing"] == false && report["sheet"]["read"] == 3
    });
    assert_eq!(library.borrow().inspect_import()["sheet"]["mode"], "add");
    assert_eq!(
        library.borrow().inspect_import()["sheet"]["subfolders"],
        true
    );
    assert_eq!(all_count(&library.borrow()), "2", "after Sync Folder…");
    let report = library.borrow().inspect_import();
    assert_eq!(report["sheet"]["catalogued"], 2, "{report:#}");
    assert_eq!(report["sheet"]["checked"], 0);
    assert_eq!(report["sheet"]["left_out_before"], 1);
    let pentax = candidate(&report, "pentax-k10d-iso100.pef");
    assert_eq!(pentax["left_out_before"], true);
    assert_eq!(pentax["checked"], false);
    let gfx = candidate(&report, "fujifilm-gfx-50r-iso100-compressed.raf");
    assert_eq!(gfx["catalogued"], true);
    assert_eq!(gfx["checked"], false);
    assert_eq!(gfx["note"], "Already in the archive");
    let gfx = gfx["index"].as_u64().expect("index");
    assert!(run("library.import.check", json!({ "index": gfx })).is_err());
    assert!(
        report["sheet"]["summary"]
            .as_str()
            .expect("summary")
            .contains("2 already in the archive, 1 left out before"),
        "{report:#}"
    );
    assert_eq!(state.get_start_label(), "Add Photos");
    run("library.import.check", json!({ "all": true })).expect("check all");
    assert_eq!(state.get_start_label(), "Add 1 Photo");
    let recent = report["sheet"]["sources"]
        .as_array()
        .expect("sources")
        .iter()
        .any(|source| source["kind"] == "recent" && source["path"] == card.display().to_string());
    assert!(recent, "the card is a recent source: {report:#}");
    ui.snapshot("import-3-again");
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(library.borrow().inspect_import()["sheet"]["open"], false);

    // Again, and Return adds the Pentax once checked: Previous Import is
    // just it.
    run("library.import.open", json!({ "path": card })).expect("open a third time");
    wait_until(&mut ui, &library, "the third listing", |report| {
        report["sheet"]["listing"] == false && report["sheet"]["count"] == 3
    });
    run("library.import.check", json!({ "all": true })).expect("check all");
    ui.press_key(Key::Return);
    wait_until(&mut ui, &library, "the second import", |report| {
        report["sheet"]["open"] == false
            && report["running"].is_null()
            && report["previous_import"]["photos"] == 1
    });
    let collections = library.borrow().inspect_collections();
    assert_eq!(collections["source"]["kind"], "import");
    assert_eq!(collections["source"]["photos"], 1);
    let all = rows(&library.borrow())
        .into_iter()
        .find(|row| row["key"] == "all")
        .expect("All Photographs");
    assert_eq!(all["count"], "3");

    // The card is as it was.
    assert_eq!(stamps(&sources), before);
    assert!(dcim.join("CLIP0001.MOV").is_file());

    drop(_installed);
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Every file under `folder`, relative to it, sorted.
fn files_under(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        for entry in std::fs::read_dir(&next).expect("read").flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.push(
                    path.strip_prefix(folder)
                        .expect("under")
                        .display()
                        .to_string(),
                );
            }
        }
    }
    found.sort();
    found
}

#[test]
fn import_copy_copies_verified_never_over_a_file_and_knows_what_it_imported() {
    require_raw_fixtures!(@three);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace = std::fs::canonicalize(std::env::temp_dir())
        .expect("temp")
        .join(format!("lysarkiv305-import-copy-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    // A card: DCIM/100TEST with three photos (one with a sidecar).
    let card = workspace.join("CARD");
    let dcim = card.join("DCIM/100TEST");
    std::fs::create_dir_all(&dcim).expect("card");
    let names = [
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "fujifilm-x-pro2-iso500-compressed.raf",
        "pentax-k10d-iso100.pef",
    ];
    let sources: Vec<PathBuf> = names.iter().map(|name| dcim.join(name)).collect();
    for (name, path) in names.iter().zip(&sources) {
        place_fixture(&fixtures.join(name), path).expect("fixture");
    }
    let sidecar = dcim.join("fujifilm-x-pro2-iso500-compressed.xmp");
    std::fs::write(&sidecar, b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>\n").expect("sidecar");
    let before = stamps(&sources);
    let sidecar_before = std::fs::read(&sidecar).expect("sidecar");
    // The destination already holds a different file under the Pentax's
    // name: it is never overwritten.
    let destination = workspace.join("Copies");
    let into = destination.join("Card Copies");
    std::fs::create_dir_all(&into).expect("destination");
    let squatter = into.join("pentax-k10d-iso100.pef");
    std::fs::write(&squatter, b"someone else's file").expect("squatter");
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
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let state = app.global::<ImportState>();

    run("library.import.open", json!({ "path": card })).expect("open the sheet");
    wait_until(&mut ui, &library, "the listing", |report| {
        report["sheet"]["listing"] == false && report["sheet"]["read"] == 3
    });
    // A folder starts in Add; Copy is remembered for folders once chosen.
    assert_eq!(library.borrow().inspect_import()["sheet"]["mode"], "add");
    run("library.import.mode", json!({ "mode": "copy" })).expect("copy");
    // Never ~/Pictures here: a temporary destination.
    run("library.import.destination", json!({ "path": destination })).expect("destination");
    run(
        "library.import.organise",
        json!({ "preset": "folder", "text": "Card Copies" }),
    )
    .expect("organise");
    let report = library.borrow().inspect_import();
    let copy = &report["sheet"]["copy"];
    assert_eq!(
        copy["destination"],
        destination.display().to_string(),
        "{report:#}"
    );
    assert_eq!(copy["organise"], "folder");
    assert_eq!(copy["rename"], "original");
    assert!(copy["problem"].is_null(), "{report:#}");
    let example = copy["example"].as_str().expect("example");
    assert!(example.contains("/Copies/Card Copies/"), "{example}");
    assert_eq!(state.get_start_label(), "Copy 3 Photos");
    assert!(state.get_can_start());

    // A template's example, then back to the original names.
    run(
        "library.import.rename",
        json!({ "preset": "template", "text": "{YYYY}-{original}" }),
    )
    .expect("rename");
    let example = library.borrow().inspect_import()["sheet"]["copy"]["example"]
        .as_str()
        .expect("example")
        .to_owned();
    let file = example.rsplit('/').next().expect("file");
    assert!(
        file.len() > 5
            && file[..4].chars().all(|c| c.is_ascii_digit())
            && names.iter().any(|name| file[5..] == **name),
        "{example}"
    );
    run("library.import.rename", json!({ "preset": "original" })).expect("original names");
    // A destination inside the source is refused.
    run(
        "library.import.destination",
        json!({ "path": card.join("inside") }),
    )
    .expect("inside");
    assert!(run("library.import.start", json!({})).is_err());
    let problem = library.borrow().inspect_import()["sheet"]["copy"]["problem"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(problem.contains("inside the source"), "{problem}");
    assert!(!card.join("inside").exists());
    run("library.import.destination", json!({ "path": destination })).expect("destination");
    for id in [
        "import.destination",
        "import.destination.choose",
        "import.organise",
        "import.organise.text",
        "import.rename",
        "import.rename.text",
        "import.example",
    ] {
        widgets::find(&app, id).unwrap_or_else(|error| panic!("{error}"));
    }
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.snapshot("import-copy-1-sheet");

    // Copy 3 Photos: each verified, the Pentax beside the other file.
    run("library.import.start", json!({})).expect("import");
    wait_until(&mut ui, &library, "the copy", |report| {
        report["running"].is_null() && report["last"]["copy"]["finished"] == true
    });
    let report = library.borrow().inspect_import();
    let copied = &report["last"]["copy"];
    assert_eq!(copied["copied"], 3, "{report:#}");
    assert_eq!(copied["failed"].as_array().map(Vec::len), Some(0));
    assert_eq!(copied["sidecars"], 1);
    assert_eq!(copied["cancelled"], false);
    assert_eq!(report["previous_import"]["mode"], "copy");
    assert_eq!(
        report["previous_import"]["destination"],
        destination.display().to_string()
    );
    assert_eq!(report["previous_import"]["photos"], 3, "{report:#}");
    let label = report["status"]["label"].as_str().expect("label");
    assert!(
        label.starts_with("Copied 3 photos from CARD to "),
        "{label}"
    );
    assert_eq!(
        files_under(&destination),
        [
            "Card Copies/fujifilm-gfx-50r-iso100-compressed.raf",
            "Card Copies/fujifilm-x-pro2-iso500-compressed.raf",
            "Card Copies/fujifilm-x-pro2-iso500-compressed.xmp",
            "Card Copies/pentax-k10d-iso100-1.pef",
            "Card Copies/pentax-k10d-iso100.pef",
        ]
    );
    assert_eq!(
        std::fs::read(&squatter).expect("squatter"),
        b"someone else's file"
    );
    for (name, source) in names.iter().zip(&sources) {
        let copy = if name.starts_with("pentax") {
            into.join("pentax-k10d-iso100-1.pef")
        } else {
            into.join(name)
        };
        assert!(
            std::fs::read(&copy).expect("copy") == std::fs::read(source).expect("source"),
            "{} differs",
            copy.display()
        );
    }
    let collections = library.borrow().inspect_collections();
    assert_eq!(collections["source"]["kind"], "import", "{collections:#}");
    assert_eq!(collections["source"]["photos"], 3);
    ui.snapshot("import-copy-2-copied");
    run("library.import.dismiss", json!({})).expect("dismiss");

    // The card again, in Copy: the two copied under their own names are
    // already imported and unchecked (Check All leaves them so), though
    // one can be checked; copied again, it is found there, not doubled.
    run("library.import.open", json!({ "path": card })).expect("open again");
    wait_until(&mut ui, &library, "the second listing", |report| {
        report["sheet"]["listing"] == false
            && report["sheet"]["read"] == 3
            && report["sheet"]["duplicates"] == 2
    });
    let report = library.borrow().inspect_import();
    assert_eq!(report["sheet"]["mode"], "copy", "{report:#}");
    let gfx = candidate(&report, "fujifilm-gfx-50r-iso100-compressed.raf");
    assert_eq!(gfx["duplicate"], true);
    assert_eq!(gfx["checked"], false);
    assert_eq!(gfx["note"], "Already imported");
    assert_eq!(
        candidate(&report, "pentax-k10d-iso100.pef")["checked"],
        true,
        "renamed on collision, so not recognised by name: {report:#}"
    );
    assert!(
        report["sheet"]["summary"]
            .as_str()
            .expect("summary")
            .contains("2 already imported"),
        "{report:#}"
    );
    run("library.import.check", json!({ "all": true })).expect("check all");
    assert_eq!(library.borrow().inspect_import()["sheet"]["checked"], 1);
    run("library.import.check", json!({ "all": false })).expect("uncheck all");
    let gfx = gfx["index"].as_u64().expect("index");
    run("library.import.check", json!({ "index": gfx })).expect("check the GFX");
    assert_eq!(state.get_start_label(), "Copy 1 Photo");
    ui.snapshot("import-copy-3-again");
    run("library.import.start", json!({})).expect("copy again");
    wait_until(&mut ui, &library, "the second copy", |report| {
        report["running"].is_null() && report["last"]["copy"]["finished"] == true
    });
    let report = library.borrow().inspect_import();
    assert_eq!(report["last"]["copy"]["copied"], 0, "{report:#}");
    assert_eq!(report["last"]["copy"]["existing"], 1);
    assert_eq!(files_under(&destination).len(), 5);

    // The card is as it was.
    assert_eq!(stamps(&sources), before);
    assert_eq!(std::fs::read(&sidecar).expect("sidecar"), sidecar_before);

    drop(_installed);
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
