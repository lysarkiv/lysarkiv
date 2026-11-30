//! Develop presets (#188): the `develop.preset.*` commands (step 1) and
//! the Develop panel's Presets section (step 2) on the real window,
//! catalog and Library, with the presets folder in a temporary directory
//! (never the user's).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use develop_settings::{ControlId, luts};
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{Harness, grid_ids, wait_for_grid};
use crate::commands::CommandError;
use crate::control::widgets;
use crate::library::{self, LibraryController};
use crate::{LibraryState, PresetState, install_library, layout};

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
    let inspect = |ui: &Harness| crate::presets::inspect(&ui.app, &ui.editor);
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

/// The panel's rows as `"Group (n)"` and `"  Name [summary]"`.
fn rows(panel: &Value) -> Vec<String> {
    panel["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| {
            if row["kind"] == "group" {
                format!(
                    "{} ({})",
                    row["name"].as_str().unwrap_or_default(),
                    row["count"]
                )
            } else {
                format!(
                    "  {} [{}]",
                    row["name"].as_str().unwrap_or_default(),
                    row["summary"].as_str().expect("summary")
                )
            }
        })
        .collect()
}

#[test]
fn the_presets_section_lists_previews_applies_and_manages_presets() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("pwl188-presets-panel-{}", std::process::id()));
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
    ui.editor.presets.borrow_mut().set_root(Some(&root));
    let installed = install_library(&ui.app, &library, &ui.editor);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let state = app.global::<PresetState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let panel = |ui: &Harness| crate::presets::inspect(&ui.app, &ui.editor)["panel"].clone();
    let contrast =
        |adjustments: &develop_settings::Adjustments| value(adjustments, ControlId::CONTRAST);
    let committed = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .clone()
    };
    let live = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .clone()
    };

    run("library.open_folder", json!({ "path": fixtures })).expect("open folder");
    wait_for_grid(&mut ui, &library, 3);
    run("library.select", json!({ "index": 0 })).expect("select");
    run("library.open", Value::Null).expect("open in Develop");
    app.set_controls_enabled(true);
    app.set_loading(false);
    app.invoke_focus_current();

    // The section is first under the histogram, open, and says how to
    // start.
    ui.render();
    let empty = panel(&ui);
    assert_eq!(empty["expanded"], true);
    assert!(rows(&empty).is_empty());
    for id in ["develop.section.presets", "preset.new", "preset.empty"] {
        assert!(widgets::find(&app, id).is_ok(), "{id}");
    }
    assert!(
        widgets::find(&app, "preset.filter").is_err(),
        "nothing to filter"
    );
    let heading = |id: &str| widgets::find(&app, id).expect(id).rect().1;
    assert!(heading("develop.section.presets") < heading("develop.section.light"));

    // Three presets in two groups; a row's summary says what it sets.
    run(
        "develop.set",
        json!({ ControlId::CONTRAST.as_str(): 40.0, ControlId::VIBRANCE.as_str(): 20.0 }),
    )
    .expect("set");
    run("develop.preset.save", json!({ "name": "Punch" })).expect("save");
    run(
        "develop.preset.save",
        json!({ "name": "Bright", "group": "Light", "groups": "exposure" }),
    )
    .expect("save");
    let temperature = value(&committed(&ui), ControlId::TEMPERATURE);
    run(
        "develop.set",
        json!({ ControlId::TEMPERATURE.as_str(): temperature + 1500.0 }),
    )
    .expect("warm");
    run(
        "develop.preset.save",
        json!({ "name": "Warm", "groups": "white_balance" }),
    )
    .expect("save");
    run(
        "develop.set",
        json!({
            ControlId::CONTRAST.as_str(): 0.0,
            ControlId::VIBRANCE.as_str(): 0.0,
            ControlId::TEMPERATURE.as_str(): temperature,
        }),
    )
    .expect("reset");
    ui.render();
    let listed = panel(&ui);
    assert_eq!(
        rows(&listed),
        [
            "Light (1)",
            "  Bright [Exposure]",
            "My Looks (2)",
            "  Punch [Tone, Colour +5]",
            "  Warm [WB]",
        ]
    );
    assert_eq!(
        listed["menu"],
        json!([
            {"group": "Light", "presets": ["Bright"]},
            {"group": "My Looks", "presets": ["Punch", "Warm"]},
        ])
    );
    assert!(widgets::find(&app, "preset.row.3").is_ok());
    ui.snapshot("presets-section");

    // A group closes, and stays closed in the catalog's layout.
    run(
        "develop.preset.group",
        json!({ "group": "Light", "expanded": false }),
    )
    .expect("close");
    ui.render();
    assert_eq!(rows(&panel(&ui))[..2], ["Light (1)", "My Looks (2)"]);
    let layout_file = crate::layout::Layout::path_for(&catalog);
    let saved = std::fs::read_to_string(&layout_file).expect("layout file");
    assert!(saved.contains("presets.collapsed=Light"), "{saved}");
    run("develop.preset.group", json!({ "group": "Light" })).expect("toggle open");
    assert_eq!(rows(&panel(&ui)).len(), 5);

    // L gives the filter the keys; typing filters and highlights the
    // first match.
    let before = committed(&ui);
    let steps = ui.steps();
    ui.key('l');
    ui.render();
    for letter in "pun".chars() {
        ui.key(letter);
    }
    ui.render();
    let filtered = panel(&ui);
    assert_eq!(filtered["filter"], "pun");
    assert_eq!(
        rows(&filtered),
        ["My Looks (1)", "  Punch [Tone, Colour +5]"]
    );
    assert_eq!(filtered["highlighted"]["name"], "Punch");

    // Up and Down preview, recording nothing.
    ui.press_key(slint::platform::Key::UpArrow);
    ui.render();
    assert_eq!(panel(&ui)["highlighted"]["name"], Value::Null);
    ui.press_key(slint::platform::Key::DownArrow);
    ui.render();
    let previewing = panel(&ui);
    assert_eq!(previewing["previewing"]["name"], "Punch");
    assert_eq!(contrast(&live(&ui)), 40.0);
    assert_eq!(contrast(&committed(&ui)), contrast(&before));
    assert_eq!(ui.steps(), steps);

    // Enter applies, as one step, and shows the Amount.
    ui.press_key(slint::platform::Key::Return);
    ui.render();
    assert_eq!(contrast(&committed(&ui)), 40.0);
    assert_eq!(ui.steps().0, steps.0 + 1);
    let applied = panel(&ui);
    assert_eq!(applied["amount"], 100.0);
    assert_eq!(applied["previewing"], Value::Null);
    assert!(widgets::find(&app, "slider.preset.amount").is_ok());
    ui.snapshot("presets-amount");

    // The Amount amends the step; collapsed, the heading names it.
    run("develop.preset.amount", json!({ "amount": 50 })).expect("amount");
    assert_eq!(contrast(&committed(&ui)), 20.0);
    assert_eq!(ui.steps().0, steps.0 + 1);
    run(
        "develop.section",
        json!({ "section": "presets", "expanded": false }),
    )
    .expect("collapse");
    ui.render();
    assert_eq!(panel(&ui)["summary"], "Punch 50 %");
    assert!(widgets::find(&app, "preset.summary").is_ok());
    ui.snapshot("presets-collapsed");

    // L on a collapsed section opens it; Esc ends the preview, clears the
    // filter and closes it again.
    app.invoke_focus_current();
    ui.key('l');
    ui.render();
    assert_eq!(panel(&ui)["expanded"], true);
    ui.key('w');
    ui.press_key(slint::platform::Key::DownArrow);
    ui.render();
    assert_eq!(panel(&ui)["previewing"]["name"], "Warm");
    ui.press_key(slint::platform::Key::Escape);
    ui.render();
    let escaped = panel(&ui);
    assert_eq!(escaped["previewing"], Value::Null);
    assert_eq!(escaped["filter"], "");
    assert_eq!(escaped["expanded"], false);
    assert_eq!(contrast(&live(&ui)), 20.0);
    assert_eq!(ui.steps().0, steps.0 + 1);
    run(
        "develop.section",
        json!({ "section": "presets", "expanded": true }),
    )
    .expect("open");
    ui.render();

    // Resting the pointer on a preset previews it; passing to another row
    // keeps it until that one's shows; leaving the list ends it at once,
    // with no timer to wait for.
    let point = |id: &str| widgets::find(&app, id).expect(id).point(0.3, 0.5);
    let move_to = |ui: &mut Harness, position: slint::LogicalPosition| {
        ui.dispatch(slint::platform::WindowEvent::PointerMoved { position });
        ui.render();
    };
    let rest = |ui: &mut Harness| {
        ui.wait(200);
        ui.render();
    };
    let outside = slint::LogicalPosition::new(5.0, 5.0);
    move_to(&mut ui, point("preset.row.4"));
    rest(&mut ui);
    assert_eq!(panel(&ui)["previewing"]["name"], "Warm");
    let white_balance = committed(&ui).white_balance;
    move_to(&mut ui, point("preset.row.3"));
    assert_eq!(
        panel(&ui)["previewing"]["name"],
        "Warm",
        "no flash between rows"
    );
    rest(&mut ui);
    assert_eq!(panel(&ui)["previewing"]["name"], "Punch");
    ui.snapshot("presets-hover");
    assert_eq!(panel(&ui)["previewing"]["name"], "Punch");
    move_to(&mut ui, outside);
    assert_eq!(panel(&ui)["previewing"], Value::Null);
    assert_eq!(committed(&ui).white_balance, white_balance);

    // The keys' highlight on the same preset does not keep the pointer's
    // preview (as the control demo does it: highlight, end, hover, leave).
    run("develop.preset.highlight", json!({ "name": "Warm" })).expect("highlight");
    run("develop.preset.preview", json!({})).expect("end preview");
    move_to(&mut ui, point("preset.row.4"));
    rest(&mut ui);
    assert_eq!(panel(&ui)["previewing"]["name"], "Warm");
    move_to(&mut ui, outside);
    assert_eq!(panel(&ui)["previewing"], Value::Null);

    // Any other edit drops a preview first, so it never reaches history.
    run("develop.preset.preview", json!({ "name": "Warm" })).expect("preview");
    assert_ne!(live(&ui).white_balance, white_balance);
    run("develop.set", json!({ ControlId::EXPOSURE.as_str(): 0.5 })).expect("set");
    assert_eq!(committed(&ui).white_balance, white_balance);
    assert_eq!(panel(&ui)["previewing"], Value::Null);

    // Save Preset: name, group and the look's groups ticked; a taken name
    // asks before replacing.
    run("develop.preset.new", Value::Null).expect("new");
    ui.render();
    let dialog = panel(&ui)["dialog"].clone();
    assert_eq!(dialog["kind"], "save");
    assert_eq!(dialog["name"], "Untitled Preset");
    assert_eq!(dialog["group"], "My Looks");
    let defaults: Vec<&str> = develop_settings::presets::PresetGroup::defaults()
        .into_iter()
        .map(|group| group.id())
        .collect();
    assert_eq!(dialog["parts"], json!(defaults));
    assert!(widgets::find(&app, "preset.dialog.confirm").is_ok());
    ui.snapshot("presets-save-dialog");
    state.set_dialog_name("Punch".into());
    state.invoke_dialog_confirm();
    assert!(
        panel(&ui)["dialog"]["error"]
            .as_str()
            .is_some_and(|error| error.contains("Replace")),
        "{}",
        panel(&ui)["dialog"]
    );
    assert_eq!(state.get_confirm_label(), "Replace");
    state.invoke_dialog_set_all(false);
    state.invoke_dialog_toggle(0);
    assert_eq!(panel(&ui)["dialog"]["parts"], json!(["white_balance"]));
    state.invoke_dialog_confirm();
    assert_eq!(panel(&ui)["dialog"], Value::Null);
    assert_eq!(
        rows(&panel(&ui))[3],
        "  Punch [WB]",
        "replaced with White Balance only"
    );

    // The row menu: move, duplicate, rename, delete (asked first).
    let index_of = |ui: &Harness, name: &str| {
        panel(ui)["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .position(|row| row["name"] == name)
            .map(|index| index as i32)
            .expect(name)
    };
    state.invoke_row_action(index_of(&ui, "Warm"), "move".into());
    assert_eq!(panel(&ui)["dialog"]["kind"], "move");
    state.set_dialog_group("Light".into());
    state.invoke_dialog_confirm();
    assert!(root.join("Presets/Light/Warm.json").is_file());
    state.invoke_row_action(index_of(&ui, "Warm"), "duplicate".into());
    assert!(root.join("Presets/Light/Warm 2.json").is_file());
    state.invoke_rename(index_of(&ui, "Warm 2"), "Cool".into());
    assert!(root.join("Presets/Light/Cool.json").is_file());
    state.invoke_row_action(index_of(&ui, "Cool"), "delete".into());
    assert!(root.join("Presets/Light/Cool.json").is_file(), "asks first");
    state.invoke_dialog_confirm();
    assert!(!root.join("Presets/Light/Cool.json").exists());
    run("develop.preset.reveal", Value::Null).expect("reveal");

    // Settings ▸ Apply Preset runs `develop.preset.apply` with the
    // preset's own parameters.
    let menu = state.get_menu();
    use slint::Model;
    let group = menu.row_data(0).expect("a group");
    let item = group.presets.row_data(0).expect("a preset");
    let params: Value = serde_json::from_str(&item.params).expect("params");
    assert_eq!(params["group"], "Light");
    run("develop.preset.apply", params).expect("menu apply");

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
