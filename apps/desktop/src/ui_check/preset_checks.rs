//! Develop presets (#188), step 1: the `develop.preset.*` commands on the
//! real window, catalog and Library, with the presets folder in a
//! temporary directory (never the user's).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use develop_settings::{ControlId, luts};
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{Harness, grid_ids, wait_for_grid};
use crate::commands::CommandError;
use crate::library::{self, LibraryController};
use crate::{LibraryState, install_library};

fn value(adjustments: &develop_settings::Adjustments, id: ControlId) -> f32 {
    develop_settings::control(id.as_str())
        .expect("registered")
        .get(adjustments)
}

#[test]
fn presets_are_saved_applied_amended_and_managed_by_command() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace = std::env::temp_dir().join(format!("pwl188-presets-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let root = workspace.join("user");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(&ui.app, Some(paths))));
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let failed = |result| matches!(result, Err(CommandError::Failed { .. }));
    let inspect = |ui: &Harness| crate::presets::inspect(&ui.editor);
    let status = || {
        let state = app.global::<LibraryState>();
        if state.get_active() {
            state.get_status_label().to_string()
        } else {
            app.get_status_label().to_string()
        }
    };

    // Every command is listed; without a presets folder they refuse.
    let listed = commands.describe();
    for id in [
        "develop.preset.list",
        "develop.preset.apply",
        "develop.preset.amount",
        "develop.preset.save",
        "develop.preset.rename",
        "develop.preset.delete",
        "develop.preset.import",
        "develop.preset.export",
    ] {
        assert!(
            listed
                .as_array()
                .expect("list")
                .iter()
                .any(|command| command["id"] == id),
            "{id}"
        );
    }
    assert!(failed(run("develop.preset.list", Value::Null)));
    assert_eq!(inspect(&ui)["root"], Value::Null);
    ui.editor.presets.borrow_mut().set_root(Some(&root));
    run("develop.preset.list", Value::Null).expect("list");
    assert_eq!(status(), "No presets yet");

    run("library.open_folder", json!({ "path": fixtures })).expect("open folder");
    wait_for_grid(&mut ui, &library, 3);
    let ids = grid_ids(&library);
    run("library.select", json!({ "index": 0 })).expect("select");
    run("library.open", Value::Null).expect("open in Develop");
    app.set_controls_enabled(true);
    app.set_loading(false);
    let committed = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .clone()
    };

    // Save: the look by default (Tone, Colour; not Exposure).
    run(
        "develop.set",
        json!({
            ControlId::EXPOSURE.as_str(): 1.0,
            ControlId::CONTRAST.as_str(): 40.0,
            ControlId::VIBRANCE.as_str(): 20.0,
        }),
    )
    .expect("set");
    run("develop.preset.save", json!({ "name": "Punch" })).expect("save");
    assert!(root.join("Presets/My Looks/Punch.json").is_file());
    assert!(failed(run(
        "develop.preset.save",
        json!({ "name": "Punch" })
    )));
    assert!(failed(run(
        "develop.preset.save",
        json!({ "name": "Other", "groups": "tone,nope" })
    )));
    run(
        "develop.preset.save",
        json!({ "name": "Bright", "group": "Light", "groups": "exposure" }),
    )
    .expect("save exposure only");
    let listed = inspect(&ui);
    let looks = listed["folders"]
        .as_array()
        .expect("folders")
        .iter()
        .find(|folder| folder["group"] == "My Looks")
        .expect("My Looks");
    let punch = &looks["presets"][0];
    assert_eq!(punch["name"], "Punch");
    let groups: Vec<&str> = punch["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        groups.contains(&"tone") && groups.contains(&"color"),
        "{groups:?}"
    );
    assert!(!groups.contains(&"exposure"), "{groups:?}");

    // Apply in Develop: one step, Exposure kept, process kept.
    run("develop.reset_all", Value::Null).expect("reset all");
    run("develop.set", json!({ ControlId::EXPOSURE.as_str(): 0.5 })).expect("exposure");
    let process = ui
        .editor
        .edits
        .borrow()
        .document()
        .committed()
        .process_version;
    let (steps, _) = ui.steps();
    run("develop.preset.apply", json!({ "name": "Punch" })).expect("apply");
    let applied = committed(&ui);
    assert_eq!(value(&applied, ControlId::CONTRAST), 40.0);
    assert_eq!(value(&applied, ControlId::VIBRANCE), 20.0);
    assert_eq!(value(&applied, ControlId::EXPOSURE), 0.5);
    assert_eq!(ui.steps().0, steps + 1);
    assert_eq!(
        ui.editor.edits.borrow().undo_label(),
        Some("Apply Preset ‘Punch’")
    );
    assert_eq!(
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .process_version,
        process
    );
    assert_eq!(inspect(&ui)["applied"]["amount_editable"], true);

    // The Amount rescales the same step, which is saved in the catalog.
    run("develop.preset.amount", json!({ "amount": 50 })).expect("amount");
    assert_eq!(value(&committed(&ui), ControlId::CONTRAST), 20.0);
    assert_eq!(ui.steps().0, steps + 1, "still one step");
    assert_eq!(
        ui.editor.edits.borrow().undo_label(),
        Some("Apply Preset ‘Punch’ 50 %")
    );
    let stored = library
        .borrow_mut()
        .settings_of(&ids[0])
        .expect("stored settings");
    assert_eq!(value(&stored.adjustments, ControlId::CONTRAST), 20.0);
    run("edit.undo", Value::Null).expect("undo");
    assert_eq!(value(&committed(&ui), ControlId::CONTRAST), 0.0);
    assert_eq!(value(&committed(&ui), ControlId::EXPOSURE), 0.5);
    assert!(failed(run(
        "develop.preset.amount",
        json!({ "amount": 80 })
    )));
    assert_eq!(inspect(&ui)["applied"]["amount_editable"], false);
    assert!(failed(run(
        "develop.preset.apply",
        json!({ "name": "Nope" })
    )));

    // A preset's LUT follows it: saved onto the shelf, and imported again
    // into a library that lacks it (as another catalog's would).
    let cube = image_domain::Lut3d::from_fn(5, |[r, g, b]| [b, r, g])
        .expect("lut")
        .to_cube();
    let cube_path = workspace.join("Rotate.cube");
    std::fs::write(&cube_path, &cube).expect("cube");
    run("develop.lut.import", json!({ "path": cube_path })).expect("import LUT");
    let id = luts::id_of(cube.as_bytes());
    run(
        "develop.preset.save",
        json!({ "name": "Rotate", "groups": "lut" }),
    )
    .expect("save LUT preset");
    assert!(luts::has_lut(&root.join("Preset LUTs"), &id));
    let library_dir = luts::library_dir_for(&catalog);
    std::fs::remove_dir_all(&library_dir).expect("forget the catalog's LUTs");
    ui.editor.luts.borrow_mut().refresh();
    run("develop.reset_all", Value::Null).expect("reset all");
    run("develop.preset.apply", json!({ "name": "Rotate" })).expect("apply LUT preset");
    assert!(luts::has_lut(&library_dir, &id), "imported from the shelf");
    assert!(status().contains("imported"), "{}", status());
    assert_eq!(committed(&ui).lut.id.as_deref(), Some(id.as_str()));

    // In the Library: the selection, one grouped step, Amount 100 only.
    run("view.grid", Value::Null).expect("grid");
    assert!(app.global::<LibraryState>().get_active());
    run("library.select_all", Value::Null).expect("select all");
    assert!(failed(run(
        "develop.preset.apply",
        json!({ "name": "Punch", "amount": 50 })
    )));
    run("develop.preset.apply", json!({ "name": "Punch" })).expect("apply to selection");
    for id in &ids {
        let settings = library.borrow_mut().settings_of(id).expect("settings");
        assert_eq!(
            value(&settings.adjustments, ControlId::CONTRAST),
            40.0,
            "{id:?}"
        );
    }
    run("edit.undo", Value::Null).expect("undo the Library step");
    for id in &ids[1..] {
        let settings = library.borrow_mut().settings_of(id).expect("settings");
        assert_eq!(
            value(&settings.adjustments, ControlId::CONTRAST),
            0.0,
            "{id:?}"
        );
    }

    // Rename and move, export, import (a unique name), delete.
    run(
        "develop.preset.rename",
        json!({ "name": "Punch", "to": "Punchy", "to_group": "Travel" }),
    )
    .expect("rename");
    assert!(root.join("Presets/Travel/Punchy.json").is_file());
    assert!(!root.join("Presets/My Looks/Punch.json").exists());
    let outside = workspace.join("outside");
    std::fs::create_dir_all(&outside).expect("outside");
    run(
        "develop.preset.export",
        json!({ "name": "Punchy", "path": outside }),
    )
    .expect("export");
    assert!(outside.join("Punchy.json").is_file());
    run(
        "develop.preset.import",
        json!({ "path": outside.join("Punchy.json"), "group": "Travel" }),
    )
    .expect("import");
    assert!(root.join("Presets/Travel/Punchy 2.json").is_file());
    assert!(failed(run(
        "develop.preset.import",
        json!({ "path": workspace.join("missing.json") })
    )));
    run(
        "develop.preset.delete",
        json!({ "name": "Punchy 2", "group": "Travel" }),
    )
    .expect("delete");
    assert!(!root.join("Presets/Travel/Punchy 2.json").exists());
    run("develop.preset.list", Value::Null).expect("list");
    assert_eq!(status(), "3 presets in 3 groups");

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
