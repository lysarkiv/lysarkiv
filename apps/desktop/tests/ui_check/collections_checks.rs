use super::*;

/// Collections (#228): the Archive sidebar in the grid (Tab), B and
/// Shift-B in the grid, the Loupe, Develop, Compare and Survey with ● on
/// the photos in the target collection, New Collection… (Cmd-N) making the
/// target, a collection as the source with Delete taking photos out of it
/// (never off the disk), Add to Collection…, the Info panel's Collections
/// row, undo, and the 13" fit with the sidebar and Info shown.
pub(super) fn collections_sidebar_target_keys_removal_picker_and_undo() {
    require_raw_fixtures!(@three);
    use crate::control::widgets;
    use serde_json::{Value, json};
    use slint::Model;

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-collections-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let files: Vec<PathBuf> = std::fs::read_dir(&fixtures)
        .expect("fixtures")
        .map(|entry| entry.expect("entry").path())
        .collect();

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let sidebar = app.global::<CollectionState>();
    let compare = app.global::<CompareState>();
    let cull = app.global::<CullState>();
    let commands = Rc::clone(&ui.editor.commands);
    let ids = grid_ids(&library);
    let report = || library.borrow().inspect_collections();
    let row = |key: &str| -> Value {
        report()["sidebar"]["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["key"] == key)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let count = |key: &str| row(key)["count"].as_str().unwrap_or_default().to_owned();
    let named = |name: &str| -> Value {
        fn find(list: &Value, name: &str) -> Option<Value> {
            list.as_array()?.iter().find_map(|collection| {
                (collection["name"] == name)
                    .then(|| collection.clone())
                    .or_else(|| find(&collection["children"], name))
            })
        }
        find(&report()["collections"], name).unwrap_or(Value::Null)
    };
    let in_target = |index: usize| library.borrow().in_target(&ids[index]);
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let develop = |ui: &Harness| {
        // Never rendered on a GPU, so nothing opens: enable the controls.
        ui.app.set_controls_enabled(true);
        ui.app.set_loading(false);
        ui.app.invoke_focus_current();
    };
    let grid = |ui: &mut Harness| {
        commands.execute("view.grid", &json!({})).expect("grid");
        ui.render();
        assert!(state.get_active());
    };

    // The sidebar shows in the grid with CATALOG and COLLECTIONS; the
    // opened folder is the source, the Quick Collection the target.
    assert!(state.get_sidebar_shown());
    for id in [
        "sidebar",
        "sidebar.section.catalog",
        "sidebar.all",
        "sidebar.quick",
        "sidebar.section.collections",
    ] {
        widgets::find(&app, id).unwrap_or_else(|error| panic!("{error}"));
    }
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    assert_eq!(report()["source"]["kind"], "folder");
    assert_eq!(report()["target_collection"]["name"], "Quick Collection");
    assert_eq!(sidebar.get_target_name(), "Quick Collection");
    assert_eq!(row("quick")["target"], true);
    assert_eq!(count("all"), "3");
    ui.snapshot("collections-1-sidebar");

    // B puts the selected photo in the Quick Collection and shows ●; B
    // again takes it out. Shift-B puts it in and moves on.
    ui.press_key(Key::Home);
    ui.key('b');
    assert!(in_target(0));
    assert!(tile_at(&app, 0).in_target);
    assert_eq!(count("quick"), "1");
    ui.key('b');
    assert!(!in_target(0));
    assert!(!tile_at(&app, 0).in_target);
    ui.shortcut(&[Key::Shift], 'B');
    assert!(in_target(0));
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]), "moved on");
    assert!(!in_target(1));
    // One undo step each.
    ui.shortcut(&[Key::Control], 'z');
    assert!(!in_target(0));
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    assert!(in_target(0));

    // Tab hides the sidebar and brings it back, in the grid only.
    ui.press_key(Key::Tab);
    assert!(!state.get_sidebar_shown());
    ui.press_key(Key::Tab);
    assert!(state.get_sidebar_shown());
    // Its splitter widens it to the right, and the width is kept.
    assert_eq!(pane_size(&ui, "side"), 280.0);
    drag_widget(&mut ui, "splitter.sidebar", (60.0, 0.0), |ui| {
        assert_eq!(pane_size(ui, "side"), 340.0, "live");
    });
    assert_eq!(pane_size(&ui, "side"), 340.0);
    assert_eq!(ui.app.get_library_sidebar_width(), 340.0);
    let (_, _, width, _) = widgets::find(&app, "sidebar").expect("sidebar").rect();
    assert_eq!(width, 340.0);

    // New Collection… (Cmd-N) with the selection, as the target.
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    assert_eq!(library.borrow().selection_ids().len(), 2);
    ui.shortcut(&[Key::Control], 'n');
    ui.render();
    assert_eq!(sidebar.get_dialog(), "collection");
    assert_eq!(report()["collection_dialog"], "collection");
    assert_eq!(sidebar.get_selection_count(), 2);
    widgets::find(&app, "collection.dialog.name").expect("name field");
    ui.snapshot("collections-2-new");
    sidebar.set_dialog_name("Book".into());
    sidebar.set_add_selection(true);
    sidebar.set_set_target(true);
    sidebar.invoke_dialog_confirm();
    ui.render();
    assert_eq!(sidebar.get_dialog(), "");
    assert_eq!(report()["target_collection"]["name"], "Book");
    assert_eq!(sidebar.get_target_name(), "Book");
    let book = report()["target_collection"]["id"].as_i64().expect("id");
    let book_key = format!("collection.{book}");
    assert_eq!(row(&book_key)["target"], true);
    assert_eq!(count(&book_key), "2");
    assert!(in_target(0) && in_target(1) && !in_target(2));

    // B in the Loupe: the photo shown, with ● on its chip and a toast;
    // Shift-B moves on.
    ui.press_key(Key::End);
    ui.key('e');
    ui.render();
    assert_eq!(layout::View::of(&app), layout::View::Loupe);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    assert!(!cull.get_develop().in_target);
    ui.key('b');
    assert!(in_target(2));
    assert!(cull.get_develop().in_target);
    ui.key('b');
    assert!(!in_target(2));
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    assert!(in_target(1));
    ui.shortcut(&[Key::Shift], 'B');
    assert!(!in_target(1));
    assert_eq!(open(&ui), Some(ids[2].clone()), "Shift-B moves on");
    ui.shortcut(&[Key::Control], 'z');
    assert!(in_target(1), "one undo step");

    // B in Develop.
    grid(&mut ui);
    ui.press_key(Key::End);
    ui.key('d');
    develop(&ui);
    assert_eq!(layout::View::of(&app), layout::View::Develop);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    let was = in_target(2);
    ui.key('b');
    assert_ne!(in_target(2), was);
    ui.key('b');
    assert_eq!(in_target(2), was);

    // B in Compare: the select (the left side).
    grid(&mut ui);
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.key('c');
    ui.render();
    assert!(compare.get_active());
    let select = open(&ui).expect("select");
    let index = ids.iter().position(|id| *id == select).expect("shown");
    let was = in_target(index);
    ui.key('b');
    assert_ne!(in_target(index), was);
    ui.key('b');
    assert_eq!(in_target(index), was);

    // B in Survey: the active photo, ● on its tile.
    grid(&mut ui);
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::End.into());
    ui.key('n');
    ui.render();
    assert!(library.borrow().surveying());
    let active = library.borrow().survey_active().expect("active");
    let index = ids.iter().position(|id| *id == active).expect("shown");
    let was = in_target(index);
    ui.key('b');
    assert_ne!(in_target(index), was);
    assert_eq!(survey_tile(&library, index)["in_target"], !was);
    ui.key('b');
    assert_eq!(in_target(index), was);
    grid(&mut ui);
    assert!(!library.borrow().surveying());

    // A click on the collection makes it the source: its two photos.
    assert!(in_target(0) && in_target(1) && !in_target(2));
    click_id(&mut ui, &format!("sidebar.{book_key}"));
    wait_for_grid(&mut ui, &library, 2);
    assert_eq!(report()["source"]["kind"], "collection");
    assert_eq!(report()["source"]["name"], "Book");
    assert_eq!(report()["source"]["photos"], 2);
    assert_eq!(row(&book_key)["current"], true);
    assert_eq!(grid_ids(&library), ids[..2]);
    ui.snapshot("collections-3-source");

    // Delete takes the selected photo out of it: one undo step, the file
    // stays.
    ui.press_key(Key::Home);
    assert!(commands.is_enabled("library.collection.remove"));
    ui.press_key(Key::Delete);
    library.borrow_mut().drain();
    ui.render();
    assert_eq!(grid_ids(&library), ids[1..2]);
    assert_eq!(count(&book_key), "1");
    assert!(files.iter().all(|file| file.exists()), "never off the disk");
    ui.shortcut(&[Key::Control], 'z');
    library.borrow_mut().drain();
    ui.render();
    assert_eq!(grid_ids(&library), ids[..2]);
    ui.press_key(Key::End);
    ui.press_key(Key::Backspace);
    library.borrow_mut().drain();
    assert_eq!(grid_ids(&library), ids[..1]);
    ui.shortcut(&[Key::Control], 'z');
    library.borrow_mut().drain();
    assert_eq!(grid_ids(&library), ids[..2]);

    // In All Photos Delete is Remove Photo… (#316): it asks, and Esc
    // keeps the photo.
    click_id(&mut ui, "sidebar.all");
    wait_for_grid(&mut ui, &library, 3);
    assert_eq!(report()["source"]["kind"], "all");
    assert!(!commands.is_enabled("library.collection.remove"));
    ui.press_key(Key::Home);
    ui.press_key(Key::Delete);
    ui.render();
    let removal = library.borrow().inspect_removal();
    assert_eq!(removal["open"], true, "{removal}");
    assert_eq!(removal["dialog"]["title"], "Remove 1 Photo");
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(library.borrow().inspect_removal()["open"], false);
    assert_eq!(grid_ids(&library).len(), 3);
    assert_eq!(count(&book_key), "2");

    // The folder opened keeps its row under FOLDERS after another source
    // is chosen (#227), and a click shows it again.
    let raw = report()["sidebar"]["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["kind"] == "folder" && row["name"] == "raw")
        .map(|row| row["key"].as_str().expect("key").to_owned())
        .expect("the opened folder's row");
    assert_eq!(count(&raw), "3");
    assert!(row("folder").is_null(), "CATALOG no longer lists it");
    click_id(&mut ui, &format!("sidebar.{raw}"));
    wait_for_grid(&mut ui, &library, 3);
    assert_eq!(report()["source"]["kind"], "folder");
    assert_eq!(row(&raw)["current"], true);
    click_id(&mut ui, "sidebar.all");
    wait_for_grid(&mut ui, &library, 3);
    assert_eq!(report()["source"]["kind"], "all");

    // Add to Collection…: type to filter, choose. Then the Info panel's
    // Collections row lists it, and × takes the photo out.
    commands
        .execute(
            "library.collection.new",
            &json!({ "name": "Trips", "kind": "set" }),
        )
        .expect("set");
    let trips = named("Trips")["id"].as_i64().expect("Trips");
    commands
        .execute(
            "library.collection.new",
            &json!({ "name": "Rome", "parent": trips }),
        )
        .expect("collection in a set");
    assert_eq!(report()["target_collection"]["name"], "Book", "kept");
    ui.press_key(Key::End);
    commands
        .execute("library.collection.pick", &json!({}))
        .expect("picker");
    ui.render();
    assert_eq!(sidebar.get_dialog(), "pick");
    // Typed into the focused filter field.
    for character in "rom".chars() {
        ui.key(character);
    }
    ui.render();
    let picked = sidebar.get_picker_rows();
    assert_eq!(picked.row_count(), 1);
    assert_eq!(picked.row_data(0).expect("row").path, "Trips");
    ui.snapshot("collections-4-picker");
    sidebar.invoke_picker_choose(0);
    assert_eq!(sidebar.get_dialog(), "");
    assert_eq!(named("Rome")["photos"], 1, "{}", report()["collections"]);
    ui.key('i');
    ui.render();
    let chips: Vec<String> = sidebar
        .get_info_collections()
        .iter()
        .map(|chip| chip.name.to_string())
        .collect();
    assert_eq!(chips, ["Rome"]);
    widgets::find(&app, "info.collections").expect("Info's Collections row");
    let rome_id = sidebar.get_info_collections().row_data(0).expect("chip").id;
    sidebar.invoke_remove_from(rome_id);
    assert_eq!(sidebar.get_info_collections().row_count(), 0);
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(sidebar.get_info_collections().row_count(), 1);

    // A set as the source shows its collections' photos.
    commands
        .execute(
            "library.source",
            &json!({ "kind": "collection", "id": trips }),
        )
        .expect("set source");
    wait_for_grid(&mut ui, &library, 1);
    assert_eq!(report()["source"]["kind"], "set");
    assert!(!commands.is_enabled("library.collection.remove"));

    // On a 13" MacBook the sidebar's rows and the Info panel's
    // Collections row show, beside a grid.
    commands
        .execute(
            "library.sidebar",
            &json!({ "section": format!("collection.{trips}"), "expanded": true }),
        )
        .expect("open Trips");
    // (The software renderer's buffer stays the harness's size, so this
    // reads the layout without drawing it.)
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    let rect = |id: &str| {
        widgets::find(&app, id)
            .unwrap_or_else(|error| panic!("{error}"))
            .rect()
    };
    for id in [
        "sidebar.all".to_owned(),
        "sidebar.quick".to_owned(),
        format!("sidebar.{book_key}"),
        format!("sidebar.collection.{trips}"),
        "info.collections".to_owned(),
    ] {
        let (x, y, width, height) = rect(&id);
        assert!(
            x >= 0.0 && y >= 0.0 && x + width <= 1440.0 && y + height <= 891.0,
            "{id} at {:?}",
            (x, y, width, height)
        );
    }
    let (sidebar_x, _, sidebar_width, _) = rect("sidebar");
    let (info_x, ..) = rect("info.collections");
    assert!(
        info_x - (sidebar_x + sidebar_width) >= 600.0,
        "room for the grid"
    );
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Smart collections (#228 step 5): one made by command shows in
/// COLLECTIONS with its gear and a count kept current off the UI thread
/// as photos are rated; as the source, the grid follows its rules. New
/// Smart Collection… opens the editor with a live count, Edit Rules…
/// changes them as one undo step, it takes no photos, and the editor fits
/// 13".
pub(super) fn smart_collections_counts_editor_and_undo() {
    require_raw_fixtures!(@three);
    use crate::control::widgets;
    use serde_json::{Value, json};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-smart-check-{}", std::process::id()));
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
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let smart = app.global::<SmartState>();
    let commands = Rc::clone(&ui.editor.commands);
    let ids = grid_ids(&library);
    let report = || library.borrow().inspect_collections();
    let row = |key: &str| -> Value {
        report()["sidebar"]["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["key"] == key)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let count = |key: &str| row(key)["count"].as_str().unwrap_or_default().to_owned();
    let run = |name: &str, params: Value| commands.execute(name, &params);
    // Until the counter has answered and `check` holds.
    let settle = |ui: &mut Harness, what: &str, check: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            library.borrow_mut().drain();
            ui.render();
            if library.borrow().smart_counts_settled() && check() {
                return;
            }
            assert!(Instant::now() < deadline, "{what} timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let rated = |stars: i64| json!({ "match": "all", "rules": [{ "field": "rating", "op": "gte", "value": stars }] });

    // One rated photo; a smart collection of the rated ones counts it.
    ui.press_key(Key::Home);
    run("cull.rate", json!({ "stars": 3 })).expect("rate");
    run(
        "library.collection.new",
        json!({ "name": "Rated", "kind": "smart", "rules": rated(2) }),
    )
    .expect("smart");
    let id = report()["collections"]
        .as_array()
        .expect("collections")
        .iter()
        .find(|collection| collection["name"] == "Rated")
        .and_then(|collection| collection["id"].as_i64())
        .expect("Rated");
    let key = format!("collection.{id}");
    assert_eq!(row(&key)["kind"], "smart");
    assert_eq!(row(&key)["target"], false, "never the target");
    settle(&mut ui, "the first count", &|| count(&key) == "1");
    widgets::find(&app, &format!("sidebar.smart.{key}")).expect("its gear");
    assert_eq!(
        app.global::<CullState>().get_undo_label(),
        "Undo New smart collection Rated"
    );
    ui.snapshot("smart-1-sidebar");

    // Rating another photo counts it too, off the UI thread.
    ui.press_key(Key::RightArrow);
    run("cull.rate", json!({ "stars": 2 })).expect("rate");
    settle(&mut ui, "the recount", &|| count(&key) == "2");

    // As the source, the grid shows what the rules match, and follows
    // them: a photo rated down leaves it.
    run("library.source", json!({ "kind": "collection", "id": id })).expect("source");
    wait_for_grid(&mut ui, &library, 2);
    assert_eq!(report()["source"]["kind"], "smart");
    assert_eq!(grid_ids(&library), vec![ids[0].clone(), ids[1].clone()]);
    ui.press_key(Key::Home);
    run("cull.rate", json!({ "stars": 1 })).expect("rate down");
    settle(&mut ui, "the grid", &|| {
        count(&key) == "1" && grid_ids(&library) == vec![ids[1].clone()]
    });
    // It takes no photos.
    let error = run("library.collection.add", json!({ "collection": id }))
        .expect_err("a smart collection takes no photos")
        .to_string();
    assert!(error.contains("smart"), "{error}");

    // Edit Rules… by command: one undo step. A folder may be given by its
    // path.
    let error = run(
        "library.collection.rules",
        json!({ "collection": id, "rules": { "match": "all", "rules": [
            { "field": "folder", "op": "in", "value": "/no/such/folder" },
        ] } }),
    )
    .expect_err("not a catalogued folder")
    .to_string();
    assert!(error.contains("no/such/folder"), "{error}");
    let here = fixtures.to_str().expect("UTF-8");
    run(
        "library.collection.rules",
        json!({ "collection": id, "rules": { "match": "all", "rules": [
            { "field": "folder", "op": "in", "value": here },
            { "field": "rating", "op": "gte", "value": 1 },
        ] } }),
    )
    .expect("rules");
    settle(&mut ui, "the new rules", &|| count(&key) == "2");
    let stored = catalog_sqlite::Library::open(&catalog)
        .expect("catalog")
        .smart_rules(catalog_sqlite::CollectionId::from_catalog(id))
        .expect("rules")
        .to_value();
    assert!(
        stored["rules"][0]["value"]["volume"].is_i64(),
        "stored as volume and path: {stored}"
    );
    assert_eq!(
        app.global::<CullState>().get_undo_label(),
        "Undo Edit rules of Rated"
    );
    library.borrow_mut().undo().expect("undo").expect("a step");
    settle(&mut ui, "undone", &|| count(&key) == "1");
    library.borrow_mut().redo().expect("redo").expect("a step");
    settle(&mut ui, "redone", &|| count(&key) == "2");

    // New Smart Collection…: the editor counts as the rules change.
    run("library.collection.new", json!({ "kind": "smart" })).expect("editor");
    ui.render();
    assert!(smart.get_open());
    assert!(library.borrow().smart_editor_open());
    for id in [
        "smart.dialog",
        "smart.dialog.name",
        "smart.dialog.match",
        "smart.rule.0.field",
        "smart.rule.0.op",
        "smart.rule.0.value",
        "smart.dialog.add_rule",
        "smart.dialog.count",
        "smart.dialog.confirm",
    ] {
        widgets::find(&app, id).unwrap_or_else(|error| panic!("{error}"));
    }
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    let editor = || report()["smart_editor"].clone();
    assert_eq!(editor()["rows"][0]["field"], "rating");
    assert_eq!(editor()["rows"][0]["op"], "gte");
    settle(&mut ui, "the editor's count", &|| {
        smart.get_count() == "2 photos match"
    });
    smart.invoke_set_value(0, "2".into());
    settle(&mut ui, "the live count", &|| {
        smart.get_count() == "1 photo match"
    });
    // A second rule, a group of any, and a flag: still counted.
    smart.invoke_add_rule(0);
    assert_eq!(editor()["rows"].as_array().expect("rows").len(), 2);
    smart.invoke_set_field(1, "flag".into());
    assert_eq!(editor()["rows"][1]["op"], "is");
    assert_eq!(editor()["rows"][1]["value"], "picked");
    settle(&mut ui, "no picks", &|| {
        smart.get_count() == "0 photos match"
    });
    smart.invoke_set_op(1, "is_not".into());
    settle(&mut ui, "unpicked", &|| {
        smart.get_count() == "1 photo match"
    });
    smart.invoke_add_group();
    assert_eq!(editor()["rows"][2]["kind"], "group");
    assert_eq!(editor()["rows"][2]["match"], "any");
    smart.invoke_remove_row(2);
    assert_eq!(editor()["rows"].as_array().expect("rows").len(), 2);
    // A value that does not read says so, and saving waits for it.
    smart.invoke_set_field(0, "iso".into());
    smart.invoke_set_value(0, "lots".into());
    ui.render();
    assert!(!editor()["error"].as_str().unwrap_or_default().is_empty());
    smart.set_name("Unpicked".into());
    smart.invoke_confirm();
    assert!(smart.get_open(), "kept open with the error");
    smart.invoke_set_value(0, "100".into());
    settle(&mut ui, "ISO", &|| smart.get_count().ends_with("match"));
    ui.snapshot("smart-2-editor");

    // The 13" fit.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for id in [
        "smart.dialog",
        "smart.dialog.count",
        "smart.dialog.cancel",
        "smart.dialog.confirm",
    ] {
        let (x, y, w, h) = widgets::find(&app, id).expect(id).rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + w <= 1440.5 && y + h <= 891.5,
            "{id} at {x} {y} {w} {h} does not fit 1440x891"
        );
    }
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();

    smart.invoke_confirm();
    ui.render();
    assert!(!smart.get_open());
    assert!(!library.borrow().smart_editor_open());
    let unpicked = report()["collections"]
        .as_array()
        .expect("collections")
        .iter()
        .find(|collection| collection["name"] == "Unpicked")
        .and_then(|collection| collection["id"].as_i64())
        .expect("Unpicked");
    let rules = catalog_sqlite::Library::open(&catalog)
        .expect("catalog")
        .smart_rules(catalog_sqlite::CollectionId::from_catalog(unpicked))
        .expect("rules")
        .to_value();
    assert_eq!(rules["rules"][0]["field"], "iso");
    assert_eq!(rules["rules"][1]["field"], "flag");
    assert_eq!(rules["rules"][1]["op"], "is_not");

    // Edit Rules… opens with its rules; Cancel leaves them.
    run("library.collection.rules", json!({ "collection": id })).expect("edit");
    ui.render();
    assert_eq!(editor()["editing"], id);
    assert_eq!(editor()["rows"][0]["field"], "folder");
    let shown = editor()["rows"][0]["value"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let value: Value = serde_json::from_str(&shown).expect("volume-relative folder choice");
    assert!(
        value["path"].as_str().unwrap().ends_with("fixtures/raw"),
        "{shown}"
    );
    assert_eq!(editor()["rows"][1]["value"], "1");
    smart.invoke_cancel();
    ui.render();
    assert!(!smart.get_open());

    // Deleting it says its photos stay.
    run(
        "library.collection.delete",
        json!({ "collection": id, "confirm": true }),
    )
    .expect("delete");
    ui.render();
    assert!(
        app.global::<CollectionState>()
            .get_dialog_note()
            .contains("photos they match stay"),
        "{}",
        app.global::<CollectionState>().get_dialog_note()
    );

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Search and smart rules on creator, copyright and place (#191 D): the
/// editor lists Creator, Copyright, City, Country and Has location with
/// clear labels; a city typed in Edit Metadata is found by the search and
/// counted by City and Has location rules, and the GFX's own creator by a
/// Creator rule.
pub(super) fn smart_rules_and_search_read_creator_copyright_and_place() {
    require_raw_fixtures!(@three);
    use serde_json::{Value, json};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-smart-describe-{}", std::process::id()));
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
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let smart = app.global::<SmartState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name: &str, params: Value| commands.execute(name, &params);
    let settle = |ui: &mut Harness, what: &str, check: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            library.borrow_mut().drain();
            ui.render();
            if library.borrow().smart_counts_settled() && check() {
                return;
            }
            assert!(Instant::now() < deadline, "{what} timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    // The GFX (first) gets a city in the catalog.
    ui.press_key(Key::Home);
    run("info.edit", json!({ "on": true })).expect("edit");
    run(
        "info.set",
        json!({ "field": "city", "value": "Copenhagen" }),
    )
    .expect("city");
    run("info.edit", json!({ "on": false })).expect("done");
    ui.render();

    // The search finds it by its city and by its file's creator.
    run("library.filter", json!({ "text": "copenhagen" })).expect("search");
    ui.render();
    assert_eq!(library.borrow().shown_count(), 1, "the city");
    ui.snapshot("smart-3-search-city");
    run("library.filter", json!({ "text": "Lawrence" })).expect("search");
    ui.render();
    assert_eq!(library.borrow().shown_count(), 1, "the creator");
    run("library.filter", json!({ "clear": true })).expect("clear");
    ui.render();
    assert_eq!(library.borrow().shown_count(), 3);

    // The editor lists the new fields with their labels.
    run("library.collection.new", json!({ "kind": "smart" })).expect("editor");
    ui.render();
    assert!(smart.get_open());
    let fields: Vec<(String, String)> = smart
        .get_field_items()
        .iter()
        .map(|item| (item.id.to_string(), item.label.to_string()))
        .collect();
    for (id, label) in [
        ("creator", "Creator"),
        ("copyright", "Copyright"),
        ("city", "City"),
        ("country", "Country"),
        ("has_location", "Has location"),
    ] {
        assert!(
            fields.contains(&(id.to_owned(), label.to_owned())),
            "{id}: {fields:?}"
        );
    }
    let editor = || library.borrow().inspect_collections()["smart_editor"].clone();
    smart.invoke_set_field(0, "city".into());
    assert_eq!(editor()["rows"][0]["op"], "contains");
    smart.invoke_set_value(0, "copenhagen".into());
    settle(&mut ui, "City contains", &|| {
        smart.get_count() == "1 photo match"
    });
    smart.invoke_add_rule(0);
    smart.invoke_set_field(1, "has_location".into());
    assert_eq!(editor()["rows"][1]["op"], "is");
    assert_eq!(editor()["rows"][1]["value"], "true");
    smart.invoke_add_rule(1);
    smart.invoke_set_field(2, "creator".into());
    smart.invoke_set_op(2, "is".into());
    smart.invoke_set_value(2, "daniel lawrence lu".into());
    assert_eq!(editor()["rows"][2]["value"], "daniel lawrence lu");
    settle(&mut ui, "Creator is", &|| {
        smart.get_count() == "1 photo match"
    });
    let problems = crate::control::widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.snapshot("smart-4-descriptive-rules");
    smart.invoke_set_value(2, "nobody".into());
    settle(&mut ui, "no such creator", &|| {
        smart.get_count() == "0 photos match"
    });
    smart.invoke_cancel();
    ui.render();
    assert!(!smart.get_open());

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(collections_checks;
    collections_sidebar_target_keys_removal_picker_and_undo,
    smart_collections_counts_editor_and_undo,
    smart_rules_and_search_read_creator_copyright_and_place,
);
