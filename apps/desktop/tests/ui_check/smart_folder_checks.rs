use super::*;
use crate::control::widgets;
use catalog_sqlite::{CollectionId, Library, VolumeId, VolumeState};
use library_index::VolumeEvent;
use serde_json::{Value, json};

#[test]
fn smart_folder_picker_and_legacy_paths_survive_offline_remount() {
    require_raw_fixtures!(@three);
    let workspace =
        std::env::temp_dir().join(format!("smart-folder-picker-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: workspace.join("cache"),
        },
    );
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let state = app.global::<SmartState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |command: &str, params: Value| commands.execute(command, &params).expect(command);

    run("library.collection.new", json!({ "kind": "smart" }));
    state.invoke_set_field(0, "folder".into());
    ui.render();
    let row = state.get_rows().row_data(0).expect("folder row");
    assert!(
        row.choice,
        "never offer a raw path field, even in an empty catalog"
    );
    assert_eq!(row.value_items.row_count(), 0);
    assert_eq!(row.value_label, "No folders in the archive");
    state.set_name("Empty".into());
    state.invoke_confirm();
    assert!(state.get_open(), "a folder must be chosen before saving");
    state.invoke_cancel();

    let fixtures = three_fixtures();
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let rules = json!({ "rules": [
        { "field": "folder", "op": "in", "value": fixtures.to_str().expect("path") }
    ] });
    // The old raw-path control input still resolves to the same stored rule.
    run(
        "library.collection.new",
        json!({ "name": "Legacy folder", "kind": "smart", "rules": rules }),
    );
    let stored_catalog = Library::open(&catalog).expect("catalog");
    // A legacy raw path above the only catalogued root is still refused.
    let above = fixtures.parent().expect("parent").to_str().expect("path");
    assert!(
        commands
            .execute(
                "library.collection.new",
                &json!({ "name": "Above root", "kind": "smart", "rules": { "rules": [
                    { "field": "folder", "op": "in", "value": above }
                ] } }),
            )
            .is_err(),
        "{above} is above the catalogued root"
    );
    if state.get_open() {
        state.invoke_cancel();
    }
    let id = library.borrow().inspect_collections()["collections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Legacy folder")
        .and_then(|row| row["id"].as_i64())
        .map(CollectionId::from_catalog)
        .expect("collection");
    let original = stored_catalog.smart_rules(id).expect("rules").to_value();
    let value = original["rules"][0]["value"].clone();
    let volume = VolumeId::from_catalog(value["volume"].as_i64().expect("volume"));

    run(
        "library.collection.rules",
        json!({ "collection": id.value() }),
    );
    ui.render();
    let row = state.get_rows().row_data(0).expect("folder row");
    assert!(row.choice);
    let selected = row
        .value_items
        .iter()
        .find(|item| item.id == row.value)
        .expect("stored folder is offered");
    assert!(selected.label.starts_with("This Mac › "), "{selected:?}");
    assert!(selected.label.ends_with("fixtures/raw"), "{selected:?}");
    assert_eq!(serde_json::from_str::<Value>(&selected.id).unwrap(), value);
    click_widget(&mut ui, "smart.rule.0.value");
    let option = format!("smart.rule.0.value.{}", selected.id);
    widgets::find(&app, &option).expect("folder picker option");
    click_widget(&mut ui, &option);
    state.invoke_set_op(0, "not_in".into());
    assert_eq!(state.get_rows().row_data(0).unwrap().value, selected.id);
    state.invoke_set_op(0, "in".into());
    state.invoke_confirm();
    assert!(!state.get_open());
    assert_eq!(stored_catalog.smart_rules(id).unwrap().to_value(), original);

    // Neither reopening offline nor saving after a mount-path change resolves
    // the selection through the obsolete absolute path.
    let mut statuses = library.borrow().volume_statuses().to_vec();
    let status = statuses
        .iter_mut()
        .find(|s| s.volume.id == volume)
        .expect("volume");
    status.volume.state = VolumeState::Offline;
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Volumes {
            volumes: statuses.clone(),
            came_online: Vec::new(),
            went_offline: vec![volume],
        }]);
    run(
        "library.collection.rules",
        json!({ "collection": id.value() }),
    );
    ui.render();
    let offline = state.get_rows().row_data(0).unwrap();
    assert_eq!(offline.value, selected.id);
    assert_eq!(offline.value_label, selected.label);
    statuses
        .iter_mut()
        .find(|s| s.volume.id == volume)
        .unwrap()
        .volume
        .mount_path = workspace.join("remounted");
    library
        .borrow_mut()
        .inject_volume_events(vec![VolumeEvent::Volumes {
            volumes: statuses,
            came_online: Vec::new(),
            went_offline: Vec::new(),
        }]);
    state.invoke_confirm();
    assert!(!state.get_open(), "offline folders can be saved");
    assert_eq!(stored_catalog.smart_rules(id).unwrap().to_value(), original);
    run(
        "library.collection.rules",
        json!({ "collection": id.value() }),
    );
    assert_eq!(
        state.get_rows().row_data(0).unwrap().value_label,
        selected.label
    );
    state.invoke_cancel();

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    drop(stored_catalog);
    let _ = std::fs::remove_dir_all(&workspace);
}
