//! Grid stacks (#320 step 3): the count badge, S, the open stack's cells,
//! selection and stepping across them, B and Delete on exact versions.

use super::*;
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
fn stacks_open_select_step_collect_and_delete_versions() {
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
