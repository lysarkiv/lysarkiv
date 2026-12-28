//! Grid stacks (#320 step 3): the count badge, S, the open stack's cells,
//! selection and stepping across them, B and Delete on exact versions.

use super::*;
use crate::CollectionState;
use catalog_sqlite::{CollectionKind, Library, VersionId};
use serde_json::{Value, json};

fn stacks(library: &RefCell<LibraryController>) -> Value {
    library.borrow().inspect_stacks()
}

fn badges(library: &RefCell<LibraryController>) -> Vec<String> {
    stacks(library)["badges"]
        .as_array()
        .expect("badges")
        .iter()
        .map(|badge| badge["badge"].as_str().expect("badge").to_owned())
        .collect()
}

#[test]
fn compare_key_opens_two_selected_versions_from_one_stack() {
    require_raw_fixtures!(@three);
    let workspace =
        std::env::temp_dir().join(format!("desktop-compare-versions-{}", std::process::id()));
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog_path = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog_path);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog_path.clone(),
            cache_dir: workspace.join("cache"),
        },
    );
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .open_folder(&three_fixtures())
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let photo = grid_ids(&library).remove(0);
    library.borrow_mut().select_id(&photo);
    let catalog = Library::open(&catalog_path).expect("catalog");
    let original = catalog.current_version(&photo).expect("original");
    for name in ["Warm", "Mono"] {
        ui.editor
            .commands
            .execute("library.versions.new", &json!({"name": name}))
            .expect("new version");
    }
    let versions = catalog.versions(&photo).expect("versions");
    let warm = &versions[1].id;
    let mono = &versions[2].id;
    assert_eq!(catalog.current_version(&photo).expect("current"), *mono);

    browse::show_grid(&ui.app, &library);
    ui.key('s');
    library.borrow_mut().click(0, false, false);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    assert_eq!(
        library.borrow().selected_open_versions(),
        [original.clone(), warm.clone()]
    );

    ui.key('c');
    assert_eq!(layout::View::of(&ui.app), layout::View::Compare);
    assert_eq!(ui.editor.candidate().as_ref(), Some(&photo));
    assert!(
        ui.app
            .global::<CompareState>()
            .get_candidate_name()
            .ends_with(" (Warm)")
    );
    assert_eq!(
        ui.editor.edits.borrow().version().expect("select").id,
        original
    );
    assert_eq!(catalog.current_version(&photo).expect("current"), *mono);

    // Esc returns to the grid with both compared versions selected, so C
    // compares them again.
    ui.press_key(Key::Escape);
    assert_eq!(layout::View::of(&ui.app), layout::View::Library);
    assert_eq!(
        library.borrow().selected_open_versions(),
        [original.clone(), warm.clone()]
    );
    ui.key('c');
    assert_eq!(layout::View::of(&ui.app), layout::View::Compare);
    assert_eq!(
        ui.editor.edits.borrow().version().expect("select").id,
        original
    );
    assert!(
        ui.app
            .global::<CompareState>()
            .get_candidate_name()
            .ends_with(" (Warm)")
    );

    drop((library, ui, catalog));
    std::fs::remove_dir_all(&workspace).expect("cleanup");
}

#[test]
fn stacks_open_select_step_collect_and_delete_versions() {
    require_raw_fixtures!(@three);
    let workspace = std::env::temp_dir().join(format!("desktop-stacks-{}", std::process::id()));
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog_path = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog_path);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog_path.clone(),
            cache_dir: workspace.join("cache"),
        },
    );
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .open_folder(&three_fixtures())
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let photo = grid_ids(&library).remove(0);
    library.borrow_mut().select_id(&photo);
    let catalog = Library::open(&catalog_path).expect("catalog");
    let original = catalog.current_version(&photo).expect("original");

    let app = ui.app.clone_strong();
    let editor = Rc::clone(&ui.editor);
    let run = |command, params| editor.commands.execute(command, &params).expect(command);
    // One version: no badge, and nothing to open.
    ui.render();
    assert!(badges(&library).is_empty());
    assert!(!editor.commands.is_enabled("library.stack.toggle"));

    run("library.versions.new", json!({"name": "Warm"}));
    run("library.versions.new", json!({"name": "Mono"}));
    browse::show_grid(&app, &library);
    let versions = catalog.versions(&photo).expect("versions");
    let ids: Vec<VersionId> = versions.iter().map(|version| version.id.clone()).collect();
    assert_eq!(versions.len(), 3);
    ui.render();
    assert_eq!(badges(&library), ["3"]);
    assert_eq!(stacks(&library)["cells"], 3);

    // S opens the stack: a cell per version, the current one current.
    assert!(editor.commands.is_enabled("library.stack.toggle"));
    ui.key('s');
    ui.render();
    assert_eq!(badges(&library), ["1/3", "2/3", "3/3"]);
    assert_eq!(stacks(&library)["cells"], 5);
    assert_eq!(stacks(&library)["current_version"]["name"], "Mono");
    assert_eq!(library.borrow().selected_index(), Some(2));
    assert!(app.global::<LibraryState>().get_stack_open());
    assert_eq!(
        library.borrow().photos().len(),
        3,
        "an open stack counts once"
    );
    // Shift-Left takes in the cell before, by version.
    run("library.move", json!({"to": "left", "extend": true}));
    assert_eq!(
        stacks(&library)["selected_versions"],
        json!([ids[1].as_str(), ids[2].as_str()])
    );
    assert_eq!(stacks(&library)["current_version"]["name"], "Warm");

    // Develop opens the cell's own version, and Right steps to the next
    // cell, the next version.
    run("view.develop", json!({}));
    assert_eq!(app.get_version_name(), "Warm");
    assert_eq!(stacks(&library)["develop_cell"], 1);
    run("nav.step", json!({"delta": 1}));
    assert_eq!(app.get_version_name(), "Mono");
    assert_eq!(stacks(&library)["develop_cell"], 2);
    run("nav.step", json!({"delta": -1}));
    run("nav.step", json!({"delta": -1}));
    assert_eq!(app.get_version_name(), "Original");
    run("view.grid", json!({}));
    assert_eq!(library.borrow().selected_index(), Some(0));
    assert_eq!(
        catalog.current_version(&photo).expect("current"),
        ids[2],
        "opening a cell does not make it current"
    );

    // B puts exactly the Original in the target collection.
    run(
        "library.collection.new",
        json!({"name": "Originals", "add": "none", "target": true}),
    );
    let collection = catalog
        .collections()
        .expect("collections")
        .into_iter()
        .find(|collection| {
            collection.name == "Originals" && collection.kind == CollectionKind::Collection
        })
        .expect("made")
        .id;
    run("library.collection.toggle", json!({}));
    assert_eq!(
        catalog
            .collection_member_versions(collection)
            .expect("versions"),
        std::iter::once(ids[0].clone()).collect()
    );
    assert_eq!(stacks(&library)["badges"][0]["in_target"], true);
    assert_eq!(stacks(&library)["badges"][2]["in_target"], false);
    run("library.undo", json!({}));
    assert!(
        catalog
            .collection_member_versions(collection)
            .expect("versions")
            .is_empty()
    );
    run("library.redo", json!({}));

    // The collection shows the version it holds, under its name.
    library
        .borrow_mut()
        .show_source(library::Source::Collection(collection))
        .expect("collection");
    ui.render();
    assert!(badges(&library).is_empty(), "one version here: no stack");
    let (jobs, _) = export::jobs(&app, &library, &editor);
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].version.as_deref(), Some("Original"));
    library
        .borrow_mut()
        .show_source(library::Source::All)
        .expect("all photos");
    assert_eq!(library.borrow().photos().len(), 3);
    library.borrow_mut().select_id(&photo);
    if !app.global::<LibraryState>().get_stack_open() {
        run("library.stack.toggle", json!({}));
    }
    assert_eq!(stacks(&library)["cells"], 5);

    // Delete on two cells deletes those versions, one undo step.
    library.borrow_mut().click(0, false, false);
    library.borrow_mut().click(1, true, false);
    assert!(editor.commands.is_enabled("library.stack.delete"));
    ui.press_key(Key::Backspace);
    assert_eq!(catalog.versions(&photo).expect("versions").len(), 1);
    assert_eq!(stacks(&library)["cells"], 3);
    run("library.undo", json!({}));
    assert_eq!(catalog.versions(&photo).expect("versions").len(), 3);
    assert_eq!(catalog.current_version(&photo).expect("current"), ids[2]);

    // Every version selected: the photo keeps them, and Remove Photo…
    // (#316) asks about the photo instead.
    if !app.global::<LibraryState>().get_stack_open() {
        run("library.stack.toggle", json!({}));
    }
    library.borrow_mut().click(0, false, false);
    library.borrow_mut().click(2, true, false);
    run("library.stack.delete", json!({}));
    assert_eq!(catalog.versions(&photo).expect("versions").len(), 3);
    assert!(app.global::<RemovePhotosState>().get_open());
    run("library.photos.remove", json!({"answer": "cancel"}));
    assert!(!app.global::<RemovePhotosState>().get_open());

    // S closes it again.
    run("library.stack.toggle", json!({}));
    assert_eq!(badges(&library), ["3"]);
    assert_ne!(original, ids[2]);
    drop((editor, library, ui, app, catalog));
    std::fs::remove_dir_all(&workspace).expect("cleanup");
}

/// Review of #361: Add to Collection, the picker, the sidebar's Add and
/// Remove from a named collection use the selected versions, as B does;
/// Delete with other photos selected asks about them instead of deleting
/// versions; culling auto-advance skips the rest of the open stack.
#[test]
fn stacks_collect_exact_versions_delete_mixed_and_advance_past() {
    require_raw_fixtures!(@three);
    let workspace =
        std::env::temp_dir().join(format!("desktop-stacks-routes-{}", std::process::id()));
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog_path = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog_path);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog_path.clone(),
            cache_dir: workspace.join("cache"),
        },
    );
    library.borrow_mut().set_caps_lock_probe(|| false);
    let _installed = crate::install_library(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .open_folder(&three_fixtures())
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let photos = grid_ids(&library);
    let photo = photos[0].clone();
    library.borrow_mut().select_id(&photo);
    let catalog = Library::open(&catalog_path).expect("catalog");
    let app = ui.app.clone_strong();
    let editor = Rc::clone(&ui.editor);
    let run = |command, params| editor.commands.execute(command, &params).expect(command);
    run("library.versions.new", json!({"name": "Warm"}));
    run("view.grid", json!({}));
    let ids: Vec<VersionId> = catalog
        .versions(&photo)
        .expect("versions")
        .into_iter()
        .map(|version| version.id)
        .collect();
    run("library.stack.toggle", json!({}));
    assert_eq!(stacks(&library)["cells"], 4);
    run(
        "library.collection.new",
        json!({"name": "Picks", "add": "none", "target": true}),
    );
    let collection = catalog
        .collections()
        .expect("collections")
        .into_iter()
        .find(|collection| collection.name == "Picks")
        .expect("made")
        .id;
    let members = || {
        catalog
            .collection_member_versions(collection)
            .expect("members")
    };
    let only = |version: &VersionId| std::iter::once(version.clone()).collect();

    // Add to Collection with the Original's cell selected adds the Original,
    // not the current version; undo takes exactly it out again.
    run("library.select", json!({"index": 0}));
    run(
        "library.collection.add",
        json!({"collection": collection.value()}),
    );
    assert_eq!(members(), only(&ids[0]));
    run("library.undo", json!({}));
    assert!(members().is_empty());

    // The picker does the same.
    run("library.collection.pick", json!({}));
    app.global::<CollectionState>().invoke_picker_choose(0);
    assert_eq!(members(), only(&ids[0]));
    run("library.undo", json!({}));
    assert!(members().is_empty());

    // And the sidebar row's Add.
    let row = (0..200)
        .find(|&index| library.borrow().row_collection(index) == Some(collection))
        .expect("sidebar row");
    app.global::<CollectionState>()
        .invoke_row_action(row as i32, "add".into());
    assert_eq!(members(), only(&ids[0]));

    // Remove from a named collection takes out only the selected version
    // (in the grid it runs with a collection shown).
    run("library.select", json!({"index": 1}));
    run("library.collection.add", json!({}));
    assert_eq!(members().len(), 2);
    library
        .borrow_mut()
        .show_source(library::Source::Collection(collection))
        .expect("collection");
    assert_eq!(badges(&library), ["1/2", "2/2"]);
    run("library.select", json!({"index": 1}));
    run(
        "library.collection.remove",
        json!({"collection": collection.value()}),
    );
    assert_eq!(members(), only(&ids[0]));
    run("library.undo", json!({}));
    assert_eq!(members().len(), 2);
    library
        .borrow_mut()
        .show_source(library::Source::All)
        .expect("all photos");
    // It closed when the collection showed one version of it.
    assert_eq!(stacks(&library)["cells"], 3);
    run("library.select", json!({"index": 0}));
    run("library.stack.toggle", json!({}));
    assert_eq!(stacks(&library)["cells"], 4);

    // Culling auto-advance moves past the rest of the open stack.
    run("library.select", json!({"index": 0}));
    run("cull.flag", json!({"flag": "pick", "advance": true}));
    assert_eq!(library.borrow().selected_index(), Some(2));
    assert_eq!(library.borrow().selected_id(), Some(&photos[1]));

    // Delete with a version cell and another photo selected asks about the
    // other photo and deletes no version.
    run("library.select", json!({"index": 1}));
    run("library.select", json!({"index": 2, "toggle": true}));
    ui.press_key(Key::Backspace);
    assert_eq!(catalog.versions(&photo).expect("versions").len(), 2);
    assert_eq!(
        library.borrow().inspect_removal()["dialog"]["photos"],
        json!([photos[1].as_str()])
    );
    run("library.photos.remove", json!({"answer": "cancel"}));

    // Select All with the stack open: every photo is asked about.
    run("library.select_all", json!({}));
    run("library.stack.delete", json!({}));
    assert_eq!(catalog.versions(&photo).expect("versions").len(), 2);
    assert_eq!(
        library.borrow().inspect_removal()["dialog"]["photos"],
        json!(photos.iter().map(PhotoId::as_str).collect::<Vec<_>>())
    );
    run("library.photos.remove", json!({"answer": "cancel"}));

    // In Survey, Add and named Remove use the active photo, not the grid's
    // selected cells.
    Library::open(&catalog_path)
        .expect("catalog")
        .remove_versions_from_collection(collection, std::slice::from_ref(&ids[0]))
        .expect("remove");
    assert_eq!(members(), only(&ids[1]));
    let other = catalog.versions(&photos[1]).expect("versions")[0]
        .id
        .clone();
    run("library.select", json!({"index": 0}));
    run("library.select", json!({"index": 2, "toggle": true}));
    run("library.survey", json!({}));
    assert!(library.borrow().surveying());
    assert!(
        (0..2).any(|index| {
            run("survey.activate", json!({"index": index}));
            library.borrow().survey_active() == Some(photos[1].clone())
        }),
        "other photo in the survey"
    );
    run(
        "library.collection.add",
        json!({"collection": collection.value()}),
    );
    assert!(members().contains(&other));
    assert_eq!(members().len(), 2);
    run(
        "library.collection.remove",
        json!({"collection": collection.value()}),
    );
    assert!(!members().contains(&other));
    assert_eq!(members(), only(&ids[1]));
    run("library.collection.pick", json!({}));
    app.global::<CollectionState>().invoke_picker_choose(0);
    assert_eq!(members().len(), 2);
    run("library.undo", json!({}));
    assert_eq!(members(), only(&ids[1]));
    app.global::<CollectionState>()
        .invoke_row_action(row as i32, "add".into());
    assert_eq!(members().len(), 2);
    run("survey.end", json!({}));
    drop((editor, library, ui, app, catalog));
    std::fs::remove_dir_all(&workspace).expect("cleanup");
}

/// Two versions of one photo side by side in an open stack (#526): in
/// Develop, the other version is prefetched as a neighbour under its own
/// version and edits, sharing the open version's RAW, so stepping between
/// the two shows each at once and never reads the file again. The pool
/// needs a GPU adapter; the check passes without one.
#[test]
fn develop_prefetches_the_other_version_of_an_open_stack() {
    require_raw_fixtures!(@three);
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let workspace =
        std::env::temp_dir().join(format!("desktop-stacks-prefetch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog_path = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog_path);
    ui.editor.develop.start_on(compositor);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog_path.clone(),
            cache_dir: workspace.join("cache"),
        },
    );
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .open_folder(&three_fixtures())
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let photo = grid_ids(&library).remove(0);
    library.borrow_mut().select_id(&photo);
    let catalog = Library::open(&catalog_path).expect("catalog");
    let editor = Rc::clone(&ui.editor);
    let run = |command, params| editor.commands.execute(command, &params).expect(command);
    run("library.versions.new", json!({"name": "Warm"}));
    run("view.grid", json!({}));
    let ids: Vec<VersionId> = catalog
        .versions(&photo)
        .expect("versions")
        .into_iter()
        .map(|version| version.id)
        .collect();
    run("library.stack.toggle", json!({}));
    assert_eq!(stacks(&library)["cells"], 4);
    let open = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .version()
            .map(|version| version.id.clone())
    };
    let pool = |ui: &Harness| ui.editor.develop.render_report().pool.expect("pool");

    // Develop keeps nothing in flight for one second.
    let quiet = |ui: &Harness, stage: &str| {
        let deadline = Instant::now() + Duration::from_secs(300);
        let mut since = Instant::now();
        while since.elapsed() < Duration::from_secs(1) {
            assert!(Instant::now() < deadline, "{stage}: {:?}", pool(ui));
            ui.editor.develop.pump();
            slint::platform::update_timers_and_animations();
            if pool(ui).decoding > 0 {
                since = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    };

    // From the next photo, Left steps to Warm, the current version. Its
    // neighbours in the direction of travel are the Original's cell, then
    // the photo just left.
    run("library.select", json!({"index": 2}));
    ui.key('d');
    pump_develop(&ui, "open the next photo");
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    pump_develop(&ui, "step to Warm");
    quiet(&ui, "prefetch");
    let before = pool(&ui);

    // The Original shows from its prefetched view, and Warm again from its
    // parked one, without reading the file.
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[0].clone()));
    pump_develop(&ui, "step to the Original");
    let stats = pool(&ui);
    assert_eq!(stats.prefetch_hits, before.prefetch_hits + 1, "{stats:?}");
    ui.press_key(Key::RightArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    pump_develop(&ui, "back to Warm");
    quiet(&ui, "settle");
    let stats = pool(&ui);
    assert_eq!(stats.prefetch_hits, before.prefetch_hits + 2, "{stats:?}");
    assert_eq!(stats.raw_reads, before.raw_reads, "{stats:?}");
    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop((editor, library, ui, catalog));
    let _ = std::fs::remove_dir_all(&workspace);
}
