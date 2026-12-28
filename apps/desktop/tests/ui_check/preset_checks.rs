//! Develop presets (#188): the `develop.preset.*` commands (step 1) and
//! the Develop panel's Presets section (step 2) on the real window,
//! catalog and Library, with the presets folder in a temporary directory
//! (never the user's).

use std::path::Path;
use std::rc::Rc;

use develop_settings::{ControlId, luts};
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{Harness, grid_ids, three_fixtures, wait_for_grid};
use crate::commands::CommandError;
use crate::control::widgets;
use crate::library;
use crate::{LibraryState, PresetState, ProblemState, install_library, layout};

fn value(adjustments: &develop_settings::Adjustments, id: ControlId) -> f32 {
    develop_settings::control(id.as_str())
        .expect("registered")
        .get(adjustments)
}

#[test]
fn presets_are_saved_applied_amended_and_managed_by_command() {
    require_raw_fixtures!(@three);
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv188-presets-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let root = workspace.join("user");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let failed = |result| matches!(result, Err(CommandError::Failed { .. }));
    let inspect = |ui: &Harness| crate::presets::inspect(&ui.app, &ui.editor);
    // What a preset command said: the Library's status line, or (in
    // Develop, where nothing goes over the photo) `ui.inspect`'s message.
    let editor = Rc::clone(&ui.editor);
    let status = || {
        let state = app.global::<LibraryState>();
        if state.get_active() {
            state.get_status_label().to_string()
        } else {
            editor.message()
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
    ui.editor.set_data_root(Some(&root));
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

    // A preset's LUT is the app's (#368): no copy of its own, and renaming
    // the LUT keeps the preset's look, its stored name following.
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
    assert!(root.join("LUTs/Rotate.cube").is_file());
    assert!(!root.join("Preset LUTs").exists(), "no shelf");
    run(
        "develop.luts.rename",
        json!({ "name": "Rotate", "to": "Rotate Look" }),
    )
    .expect("rename LUT");
    let presets = develop_settings::presets::PresetStore::in_dir(&root);
    assert_eq!(presets.using_lut(&id).len(), 1);
    run("develop.reset_all", Value::Null).expect("reset all");
    run("develop.preset.apply", json!({ "name": "Rotate" })).expect("apply LUT preset");
    assert_eq!(committed(&ui).lut.id.as_deref(), Some(id.as_str()));
    assert_eq!(committed(&ui).lut.name, "Rotate Look");
    assert!(!committed(&ui).lut.is_missing());

    // Nothing goes over the photo: the status chip is for render status
    // and problems, and the Presets panel shows what changed. `ui.inspect`
    // keeps what the command said.
    let problem = || app.global::<ProblemState>().get_message().to_string();
    let chip_quiet = || !app.get_status_label().contains("Preset");
    assert_eq!(status(), "Apply Preset ‘Rotate’");
    assert!(chip_quiet(), "{}", app.get_status_label());
    assert_eq!(problem(), "");
    // Again: it changes nothing, so it says nothing either.
    run("develop.preset.apply", json!({ "name": "Rotate" })).expect("apply again");
    assert!(status().contains("already has"), "{}", status());
    assert!(chip_quiet(), "{}", app.get_status_label());
    assert_eq!(problem(), "");
    // A missing LUT needs attention: the rest applies, and the problem
    // banner says so.
    // (A copy of Rotate naming a LUT the app has never had: with only
    // the LUT, it changes nothing here.)
    let rotate = root.join("Presets/My Looks/Rotate.json");
    let lost = std::fs::read_to_string(&rotate)
        .expect("Rotate")
        .replace(&id, &luts::id_of(b"never imported"))
        .replace("\"Rotate\"", "\"Lost\"");
    std::fs::write(rotate.with_file_name("Lost.json"), lost).expect("Lost");
    run("develop.reset_all", Value::Null).expect("reset all");
    run("develop.preset.apply", json!({ "name": "Lost" })).expect("apply without its LUT");
    assert_eq!(
        problem(),
        "Presets: Apply Preset: this photo already has “Lost”; \
         LUT “Rotate Look” missing, so the rest was applied"
    );
    assert!(chip_quiet(), "{}", app.get_status_label());
    // The next preset action puts the banner away.
    run("develop.preset.delete", json!({ "name": "Lost" })).expect("delete Lost");
    assert_eq!(problem(), "");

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
    run("edit.undo", Value::Null).expect("undo the archive step");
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
    require_raw_fixtures!(@three);
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv188-presets-panel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let root = workspace.join("user");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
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
            "  Punch [Tone, Colour +9]",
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
        ["My Looks (1)", "  Punch [Tone, Colour +9]"]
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

    // Photo ▸ Apply Preset runs `develop.preset.apply` with the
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

/// Favourite presets (#439): added and removed from a row's right-click
/// and ⋯ menus (no star on every row), listed by name in a Favourites
/// group at the top that is hidden when empty, and kept in each preset's
/// file through a rename, a move and reading the folder again at launch.
#[test]
fn favourites_are_added_from_the_row_menus_and_follow_their_presets() {
    require_raw_fixtures!(@three);
    use slint::platform::{PointerEventButton, WindowEvent};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv439-favourites-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let root = workspace.join("user");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    ui.editor.presets.borrow_mut().set_root(Some(&root));
    let installed = install_library(&ui.app, &library, &ui.editor);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let panel = |ui: &Harness| crate::presets::inspect(&ui.app, &ui.editor)["panel"].clone();
    let listed = |ui: &mut Harness| {
        ui.render();
        rows(&panel(ui))
    };
    let index_of = |ui: &Harness, name: &str| {
        panel(ui)["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .position(|row| row["name"] == name)
            .expect(name)
    };
    let choose = |ui: &mut Harness, title: &str| {
        let (at, _) = super::popup_item(ui, title).unwrap_or_else(|| panic!("no {title}"));
        ui.click(at.x, at.y);
        ui.render();
    };

    run("library.open_folder", json!({ "path": fixtures })).expect("open folder");
    wait_for_grid(&mut ui, &library, 3);
    run("library.select", json!({ "index": 0 })).expect("select");
    run("library.open", Value::Null).expect("open in Develop");
    app.set_controls_enabled(true);
    app.set_loading(false);
    for (name, group) in [
        ("Punch", "My Looks"),
        ("Warm", "My Looks"),
        ("Bright", "Light"),
    ] {
        run(
            "develop.preset.save",
            json!({ "name": name, "group": group, "groups": "exposure" }),
        )
        .expect("save");
    }
    let plain = [
        "Light (1)",
        "  Bright [Exposure]",
        "My Looks (2)",
        "  Punch [Exposure]",
        "  Warm [Exposure]",
    ];
    assert_eq!(listed(&mut ui), plain, "no Favourites group while empty");

    // A right-click on Warm: Add to Favourites.
    let at = widgets::find(&app, &format!("preset.row.{}", index_of(&ui, "Warm")))
        .expect("Warm")
        .point(0.3, 0.5);
    ui.dispatch(WindowEvent::PointerMoved { position: at });
    for pressed in [true, false] {
        let button = PointerEventButton::Right;
        ui.dispatch(if pressed {
            WindowEvent::PointerPressed {
                position: at,
                button,
            }
        } else {
            WindowEvent::PointerReleased {
                position: at,
                button,
            }
        });
    }
    ui.render();
    choose(&mut ui, "Add to Favourites");
    assert_eq!(
        listed(&mut ui)[..3],
        ["Favourites (1)", "  Warm [Exposure]", "Light (1)"]
    );
    assert_eq!(panel(&ui)["rows"][1]["favourite"], true);

    // The ⋯ menu on Bright: the group lists them by name.
    let menu = format!("preset.menu.{}", index_of(&ui, "Bright"));
    super::click_widget(&mut ui, &menu);
    choose(&mut ui, "Add to Favourites");
    assert_eq!(
        listed(&mut ui)[..4],
        [
            "Favourites (2)",
            "  Bright [Exposure]",
            "  Warm [Exposure]",
            "Light (1)"
        ]
    );
    ui.snapshot("presets-favourites");

    // A rename and a move keep it a favourite: it is in the file.
    run(
        "develop.preset.rename",
        json!({ "name": "Warm", "group": "My Looks", "to": "Amber", "to_group": "Light" }),
    )
    .expect("rename and move");
    let file = std::fs::read_to_string(root.join("Presets/Light/Amber.json")).expect("file");
    assert!(file.contains("\"favourite\": true"), "{file}");
    assert_eq!(
        listed(&mut ui)[..3],
        [
            "Favourites (2)",
            "  Amber [Exposure]",
            "  Bright [Exposure]"
        ]
    );

    // Read again as at launch, then removed from the Favourites row's ⋯
    // menu, which offers Remove now.
    ui.editor.presets.borrow_mut().set_root(Some(&root));
    crate::presets::publish_rows(&ui.app, &ui.editor);
    assert_eq!(listed(&mut ui)[0], "Favourites (2)");
    super::click_widget(&mut ui, "preset.menu.1");
    assert!(super::popup_item(&ui, "Add to Favourites").is_none());
    choose(&mut ui, "Remove from Favourites");
    assert_eq!(
        listed(&mut ui)[..2],
        ["Favourites (1)", "  Bright [Exposure]"]
    );
    run(
        "develop.preset.favourite",
        json!({ "name": "Bright", "favourite": false }),
    )
    .expect("remove by command");
    assert_eq!(
        listed(&mut ui),
        [
            "Light (2)",
            "  Amber [Exposure]",
            "  Bright [Exposure]",
            "My Looks (1)",
            "  Punch [Exposure]",
        ],
        "the group hides when empty"
    );

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Import Presets… (#175, #255): the dry-run review of synthetic
/// Lightroom and Camera Raw presets (never a real pack), its rows and
/// group, the import as one archive undo step, and the dialog on a 13"
/// screen; then a folder of mixed formats, each read by its content
/// (a template named .json, a Lysarkiv preset), and a failure the problem
/// banner shows.
#[test]
fn lightroom_presets_are_reviewed_then_imported_as_one_undo_step() {
    use super::{HEIGHT, WIDTH};
    use crate::{CullState, PresetImportState};

    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/preset-import/tests/fixtures");
    let workspace = std::env::temp_dir().join(format!(
        "lysarkiv175-preset-import-ui-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let root = workspace.join("user");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    ui.editor.presets.borrow_mut().set_root(Some(&root));
    let installed = install_library(&ui.app, &library, &ui.editor);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let state = app.global::<PresetImportState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let failed = |result| matches!(result, Err(CommandError::Failed { .. }));
    let review = |ui: &Harness| crate::presets::inspect(&ui.app, &ui.editor)["import"].clone();
    // Reading and writing the presets run on a thread; wait for them.
    let finish = || crate::presets::pump_import(true);
    let labels = |review: &Value| -> Vec<String> {
        review["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| {
                format!(
                    "{} {}",
                    row["kind"].as_str().expect("kind"),
                    row["label"].as_str().expect("label")
                )
            })
            .collect()
    };
    let presets = root.join("Presets");
    let imported = [
        presets.join("Synthetic Pack/Synthetic Film.json"),
        presets.join("Synthetic Pack/Synthetic Fade.json"),
        presets.join("Synthetic Camera Raw Pack/Synthetic Film.json"),
    ];

    // A folder without presets: the review says so, and imports nothing.
    std::fs::create_dir_all(workspace.join("empty")).expect("empty");
    run(
        "preset_import.open",
        json!({ "path": workspace.join("empty") }),
    )
    .expect("start reading");
    finish();
    assert!(state.get_open());
    let empty = review(&ui);
    assert!(
        empty["problem"]
            .as_str()
            .is_some_and(|problem| problem.starts_with("No presets found")),
        "{empty:#}"
    );
    assert_eq!(empty["to_import"], 0);
    assert!(failed(run("preset_import.import", Value::Null)));
    run("preset_import.close", Value::Null).expect("close");
    assert!(!state.get_open());

    // The review: two packs, closed, a line each; nothing written yet.
    run("preset_import.open", json!({ "path": fixtures })).expect("open the review");
    finish();
    assert!(state.get_open());
    let first = review(&ui);
    assert_eq!(first["to_import"], 3);
    assert_eq!(
        labels(&first),
        ["group Synthetic Pack", "group Synthetic Camera Raw Pack"]
    );
    assert_eq!(first["import_label"], "Import 3 Presets");
    let tools: Vec<&str> = first["missing_tools"]
        .as_array()
        .expect("missing tools")
        .iter()
        .map(|usage| usage["tool"].as_str().expect("tool"))
        .collect();
    assert!(tools.contains(&"Dehaze"), "{tools:?}");
    assert!(!presets.exists(), "a dry run writes nothing");

    // A pack opens with its presets, a preset with its fields.
    run("preset_import.toggle", json!({ "row": 0 })).expect("open the pack");
    let rows = labels(&review(&ui));
    assert_eq!(
        rows,
        [
            "group Synthetic Pack",
            "preset Synthetic Fade",
            "preset Synthetic Film",
            "preset Synthetic Haze",
            "group Synthetic Camera Raw Pack",
        ]
    );
    run("preset_import.toggle", json!({ "row": 2 })).expect("open the film preset");
    let opened = review(&ui);
    let rows = labels(&opened);
    assert!(rows.len() > 10, "{rows:?}");
    assert!(
        rows.contains(&"field ToneCurvePV2012Red".to_owned()),
        "{rows:?}"
    );
    assert!(
        rows.contains(&"field HueAdjustmentRed".to_owned()),
        "{rows:?}"
    );
    assert!(rows.contains(&"field RedHue".to_owned()), "{rows:?}");
    assert!(run("preset_import.toggle", json!({ "row": 99_999 })).is_err());

    // Every control is labelled, and the dialog fits a 13" screen with
    // the fields shown.
    ui.render();
    ui.snapshot("preset-import-review");
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    let inside = |ui: &Harness, width: f32, height: f32| {
        for id in [
            "preset_import.dialog",
            "preset_import.report",
            "preset_import.group",
            "preset_import.close",
            "preset_import.import",
        ] {
            let (x, y, w, h) = widgets::find(&ui.app, id).expect(id).rect();
            assert!(
                x >= 0.0 && y >= 0.0 && x + w <= width + 0.5 && y + h <= height + 0.5,
                "{id} at {x} {y} {w} {h} is outside {width}x{height}"
            );
        }
    };
    inside(&ui, WIDTH as f32, HEIGHT as f32);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    // Laid out, not rendered: the harness's buffer is the harness window's.
    inside(&ui, 1440.0, 891.0);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();

    // One group for all of them, then back to a group per pack.
    super::click_widget(&mut ui, "preset_import.group");
    super::type_text(&ui, "A much longer typed group");
    assert_eq!(review(&ui)["group"], "A much longer typed group");
    run("preset_import.group", json!({ "group": "Film Looks" })).expect("one group");
    ui.render();
    super::click_widget(&mut ui, "preset_import.group");
    ui.shortcut(&[slint::platform::Key::Control], 'z');
    assert_eq!(
        review(&ui)["group"],
        "Film Looks",
        "the new editor has no old undo history"
    );
    let grouped = review(&ui);
    assert_eq!(grouped["groups"], json!(["Film Looks"]));
    // The .xmp twin of Synthetic Film holds the same values: in one
    // group it is the same preset, imported once.
    assert_eq!(grouped["to_import"], 2, "{grouped:#}");
    run("preset_import.group", json!({ "group": "" })).expect("a group per pack");
    assert_eq!(review(&ui)["groups"].as_array().expect("groups").len(), 2);

    // Import: the presets, as one archive step.
    run("preset_import.import", Value::Null).expect("import");
    finish();
    assert!(!state.get_open());
    assert_eq!(review(&ui), Value::Null);
    for path in &imported {
        assert!(path.is_file(), "{} is missing", path.display());
    }
    assert!(!presets.join("Synthetic Pack/Synthetic Haze.json").exists());
    let listed = crate::presets::inspect(&ui.app, &ui.editor)["folders"].clone();
    assert!(
        listed
            .as_array()
            .expect("folders")
            .iter()
            .any(|folder| folder["group"] == "Synthetic Camera Raw Pack"),
        "{listed:#}"
    );
    assert_eq!(
        app.global::<CullState>().get_undo_label(),
        "Undo Import Presets (3)"
    );

    // A second review finds them imported already.
    run("preset_import.open", json!({ "path": fixtures })).expect("review again");
    finish();
    assert_eq!(review(&ui)["to_import"], 0);
    assert!(failed(run("preset_import.import", Value::Null)));
    run("preset_import.close", Value::Null).expect("close");
    assert!(!state.get_open());
    assert!(run("preset_import.import", Value::Null).is_err(), "closed");

    // Undo removes them; redo writes them again.
    run("library.undo", json!({})).expect("undo");
    for path in &imported {
        assert!(!path.exists(), "{} is still there", path.display());
    }
    assert!(
        !crate::presets::inspect(&ui.app, &ui.editor)["folders"]
            .as_array()
            .expect("folders")
            .iter()
            .any(|folder| folder["group"] == "Synthetic Camera Raw Pack")
    );
    run("library.redo", json!({})).expect("redo");
    for path in &imported {
        assert!(path.is_file(), "{} was not restored", path.display());
    }

    // A folder of mixed formats (#255): each file's format is read from
    // its content, whatever its extension, and shown on its row.
    let mixed = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/preset-import/tests/mixed/Synthetic Mixed Pack");
    run("preset_import.open", json!({ "path": mixed })).expect("review the mix");
    finish();
    let opened = review(&ui);
    let formats: Vec<(String, String)> = opened["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| {
            (
                item["file"].as_str().expect("file").to_owned(),
                item["format"].as_str().expect("format").to_owned(),
            )
        })
        .collect();
    for (file, format) in [
        ("Synthetic Json Template.json", "lrtemplate"),
        ("Synthetic Returned.json", "lrtemplate"),
        ("Synthetic Classic.lrtemplate", "lrtemplate"),
        ("Synthetic Camera Raw.xmp", "XMP"),
        ("Synthetic Look.json", "Lysarkiv"),
        ("notes.json", "unknown"),
    ] {
        assert!(
            formats.contains(&(file.to_owned(), format.to_owned())),
            "{file} as {format}: {formats:?}"
        );
    }
    assert_eq!(opened["to_import"], 5, "{opened:#}");
    let shown: Vec<&str> = opened["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter(|row| row["kind"] == "preset")
        .map(|row| row["value"].as_str().expect("value"))
        .collect();
    assert!(
        shown.contains(&"Lysarkiv") && shown.contains(&"lrtemplate"),
        "{shown:?}"
    );
    ui.render();
    ui.snapshot("preset-import-mixed");
    run("preset_import.close", Value::Null).expect("close the mix");

    // Import Preset with a template named .json goes to the review.
    run(
        "develop.preset.import",
        json!({ "path": mixed.join("Synthetic Json Template.json") }),
    )
    .expect("review the template");
    finish();
    assert!(state.get_open());
    assert_eq!(review(&ui)["items"][0]["format"], "lrtemplate");
    run("preset_import.close", Value::Null).expect("close the template");

    // A failure shows in the problem banner until the next action works.
    let problem = || crate::help::inspect_problem(&app);
    assert_eq!(problem(), Value::Null);
    assert!(failed(run(
        "develop.preset.import",
        json!({ "path": mixed.join("notes.json") })
    )));
    assert!(
        problem()
            .as_str()
            .is_some_and(|message| message.starts_with("Presets: ")),
        "{}",
        problem()
    );
    ui.render();
    ui.snapshot("problem-banner");
    let (x, y, w, h) = widgets::find(&ui.app, "problem.banner")
        .expect("the banner")
        .rect();
    assert!(
        x >= 0.0 && y >= 0.0 && x + w <= WIDTH as f32 + 0.5 && y + h <= HEIGHT as f32 + 0.5,
        "the banner at {x} {y} {w} {h}"
    );
    assert!(widgets::find(&ui.app, "problem.dismiss").is_ok());
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    run("develop.preset.list", Value::Null).expect("list");
    assert_eq!(problem(), Value::Null);

    drop(installed);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The line under the Amount (#256) names what a preset switches at any
/// Amount above 0 rather than fading: shown for a black & white preset,
/// hidden for one whose curves fade.
#[test]
fn the_amount_names_what_switches_at_any_amount() {
    require_raw_fixtures!(@three);
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv256-amount-note-{}", std::process::id()));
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
    ui.editor
        .presets
        .borrow_mut()
        .set_root(Some(&workspace.join("user")));
    let installed = install_library(&ui.app, &library, &ui.editor);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let panel = |ui: &Harness| crate::presets::inspect(&ui.app, &ui.editor)["panel"].clone();

    run("library.open_folder", json!({ "path": fixtures })).expect("open folder");
    wait_for_grid(&mut ui, &library, 3);
    run("library.select", json!({ "index": 0 })).expect("select");
    run("library.open", Value::Null).expect("open in Develop");
    app.set_controls_enabled(true);
    app.set_loading(false);

    // A black & white look, and a curves-only one in colour.
    run("develop.black_white", json!({ "enabled": true })).expect("mono");
    run("develop.preset.save", json!({ "name": "Mono" })).expect("save");
    run("develop.black_white", json!({ "enabled": false })).expect("colour");
    run(
        "develop.tone_curve.points",
        json!({ "channel": "red", "points": "0:0,64:40,255:255" }),
    )
    .expect("curve");
    run("develop.preset.save", json!({ "name": "Curves" })).expect("save");
    run(
        "develop.tone_curve.points",
        json!({ "channel": "red", "points": "off" }),
    )
    .expect("straight");
    ui.render();

    run("develop.preset.apply", json!({ "name": "Curves" })).expect("apply");
    run("develop.preset.amount", json!({ "amount": 1 })).expect("amount");
    ui.render();
    let faded = panel(&ui);
    assert_eq!(faded["amount"], 1.0);
    assert_eq!(faded["amount_note"], "", "curves fade");
    assert!(widgets::find(&app, "preset.amount.note").is_err());
    run("edit.undo", Value::Null).expect("undo");

    run("develop.preset.apply", json!({ "name": "Mono" })).expect("apply");
    run("develop.preset.amount", json!({ "amount": 1 })).expect("amount");
    ui.render();
    let switched = panel(&ui);
    assert_eq!(
        switched["amount_note"],
        "Applied fully at any amount above 0: Black & White"
    );
    assert!(widgets::find(&app, "preset.amount.note").is_ok());
    ui.snapshot("presets-amount-note");
    // At 0 % nothing is applied, but the note still warns before a drag.
    run("develop.preset.amount", json!({ "amount": 0 })).expect("amount");
    ui.render();
    let none = panel(&ui);
    assert_eq!(none["amount"], 0.0);
    assert_eq!(none["amount_note"], switched["amount_note"]);
    assert!(widgets::find(&app, "preset.amount.note").is_ok());

    drop(installed);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Import Presets… with thousands of presets (synthetic, tiny): reading
/// and writing them run on a thread while the review shows how far they
/// are, `ui.settle` waits (the import counts as busy), nothing starts a
/// second import, and Cancel stops before the next preset, keeping the
/// presets written as one undo step.
#[test]
fn a_large_preset_import_shows_progress_and_stops_on_cancel() {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use crate::{CullState, PresetImportState};

    const COUNT: usize = 3_000;
    let workspace = std::env::temp_dir().join(format!(
        "lysarkiv-preset-import-many-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    let pack = workspace.join("Synthetic Many");
    std::fs::create_dir_all(&pack).expect("pack");
    for number in 0..COUNT {
        std::fs::write(
            pack.join(format!("Look {number:04}.lrtemplate")),
            format!(
                "s = {{ title = \"Synthetic Look {number:04}\", type = \"Develop\", \
                 value = {{ settings = {{ Exposure2012 = 0.{number} }} }} }}"
            ),
        )
        .expect("template");
    }
    let catalog = workspace.join("catalog.sqlite3");
    let root = workspace.join("user");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    ui.editor.presets.borrow_mut().set_root(Some(&root));
    let installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let state = app.global::<PresetImportState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let review = |ui: &Harness| crate::presets::inspect(&ui.app, &ui.editor)["import"].clone();
    let hooks = crate::worker::hooks();
    // The worker reports, then waits before file `at`, so the review is
    // certainly mid-way; the app's event loop pumps, here the check does.
    let hold_at = |at: usize| {
        hooks.hold_from.store(at, Ordering::Release);
        hooks.hold.store(true, Ordering::Release);
    };
    let wait_for = |ui: &Harness, busy: &str| {
        let deadline = Instant::now() + Duration::from_secs(60);
        while review(ui)["busy"] != busy {
            assert!(
                Instant::now() < deadline,
                "never {busy}: {}",
                review(ui)["busy"]
            );
            std::thread::sleep(Duration::from_millis(2));
            crate::presets::pump_import(false);
        }
    };
    let enabled =
        |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).to_json()["enabled"] == true;
    let group = root.join("Presets/Synthetic Many");
    let written = || std::fs::read_dir(&group).map_or(0, |files| files.count());

    // Reading: the review opens at once and says how far it is.
    hold_at(1_200);
    run("preset_import.open", json!({ "path": pack })).expect("open");
    assert!(state.get_open());
    wait_for(&ui, "Reading presets: 1,200 of 3,000…");
    assert!(crate::presets::import_busy(&ui.editor), "ui.settle waits");
    assert!(state.get_busy());
    assert_eq!(state.get_problem(), "Reading presets: 1,200 of 3,000…");
    ui.render();
    assert!(!enabled(&ui, "preset_import.import"));
    assert!(!enabled(&ui, "preset_import.group"));
    assert!(enabled(&ui, "preset_import.close"));
    assert!(run("preset_import.group", json!({ "group": "Other" })).is_err());
    assert!(run("preset_import.import", Value::Null).is_err());
    hooks.hold.store(false, Ordering::Release);
    crate::presets::pump_import(true);
    assert!(!crate::presets::import_busy(&ui.editor));
    let read = review(&ui);
    assert_eq!(read["to_import"], COUNT, "{}", read["problem"]);
    assert_eq!(read["busy"], Value::Null);
    assert_eq!(read["import_label"], "Import 3,000 Presets");
    ui.render();
    assert!(enabled(&ui, "preset_import.import"));
    assert!(enabled(&ui, "preset_import.group"));

    // Importing: the review stays open, says how far it is, and nothing
    // starts a second import.
    hold_at(800);
    run("preset_import.import", Value::Null).expect("import");
    wait_for(&ui, "Importing: 800 of 3,000…");
    assert!(crate::presets::import_busy(&ui.editor), "ui.settle waits");
    assert!(state.get_open() && state.get_busy());
    ui.render();
    ui.snapshot("preset-import-progress");
    assert!(!enabled(&ui, "preset_import.import"));
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    assert!(run("preset_import.open", json!({ "path": pack })).is_err());
    assert!(
        run(
            "develop.preset.import",
            json!({ "path": pack.join("Look 0000.lrtemplate") })
        )
        .is_err()
    );
    assert!(run("preset_import.import", Value::Null).is_err());

    // Cancel: the dialog closes, but the import stays busy until its
    // worker has stopped before the next preset and said what it wrote.
    run("preset_import.close", Value::Null).expect("cancel");
    ui.render();
    assert!(!state.get_open());
    assert_eq!(review(&ui)["stopping"], true);
    assert!(crate::presets::import_busy(&ui.editor), "still stopping");
    assert!(run("preset_import.open", json!({ "path": pack })).is_err());
    assert!(run("preset_import.close", Value::Null).is_err(), "closing");
    hooks.hold.store(false, Ordering::Release);
    hooks.hold_from.store(0, Ordering::Release);
    crate::presets::pump_import(true);
    assert!(!crate::presets::import_busy(&ui.editor));
    assert_eq!(review(&ui), Value::Null);
    assert_eq!(written(), 800, "the presets written before Cancel stay");
    let status = if app.global::<LibraryState>().get_active() {
        app.global::<LibraryState>().get_status_label().to_string()
    } else {
        ui.editor.message()
    };
    assert_eq!(
        status,
        "Imported 800 presets of 3,000; stopped before the rest"
    );
    assert_eq!(
        app.global::<CullState>().get_undo_label(),
        "Undo Import Presets (800)"
    );
    assert_eq!(
        crate::presets::inspect(&ui.app, &ui.editor)["folders"][0]["presets"]
            .as_array()
            .map(Vec::len),
        Some(800)
    );
    run("library.undo", json!({})).expect("undo");
    assert_eq!(written(), 0);

    drop(installed);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Import Presets and Import from Lightroom / Camera Raw… never write the
/// presets at the same time, whichever starts first, even when the other's
/// review was already open; while either writes, nothing saves, renames,
/// deletes or duplicates a preset, and Library undo leaves an earlier
/// Import Presets alone (the import knows each group's names from when it
/// started).
#[test]
fn imports_and_preset_changes_never_write_the_presets_at_once() {
    use std::sync::atomic::Ordering;

    let workspace = std::env::temp_dir().join(format!(
        "lysarkiv-preset-import-crossing-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    let templates = |dir: &Path, prefix: &str| {
        std::fs::create_dir_all(dir).expect("pack");
        for number in 0..3 {
            std::fs::write(
                dir.join(format!("{prefix} {number}.lrtemplate")),
                format!(
                    "s = {{ title = \"{prefix} {number}\", type = \"Develop\", \
                     value = {{ settings = {{ Exposure2012 = 0.{number} }} }} }}"
                ),
            )
            .expect("template");
        }
    };
    let first = workspace.join("Pack A");
    let second = workspace.join("Pack B");
    let backup = workspace.join("Backup");
    let later = workspace.join("Later Backup");
    templates(&first, "Look A");
    templates(&second, "Look B");
    templates(&backup.join("Develop Presets/Moved"), "Look C");
    templates(&later.join("Develop Presets/Later"), "Look D");
    let catalog = workspace.join("catalog.sqlite3");
    let root = workspace.join("user");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    ui.editor.set_data_root(Some(&root));
    let installed = install_library(&ui.app, &library, &ui.editor);
    crate::camera_profile::store::install(&ui.app, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let refused = |id: &str, params: Value| match run(id, params) {
        Err(CommandError::Failed { reason, .. }) => {
            assert_eq!(reason, "an import is still running or stopping", "{id}");
        }
        other => panic!("{id} was not refused: {other:?}"),
    };
    let count = |group: &str| {
        std::fs::read_dir(root.join("Presets").join(group)).map_or(0, |files| files.count())
    };
    let status = || {
        let state = app.global::<LibraryState>();
        if state.get_active() {
            state.get_status_label().to_string()
        } else {
            app.get_status_label().to_string()
        }
    };
    // A LUT: renaming or moving one rewrites the presets that use it.
    let cube = workspace.join("Teal.cube");
    let teal = image_domain::Lut3d::from_fn(2, |[r, g, b]| [g, b, r]).expect("lut");
    std::fs::write(&cube, teal.to_cube()).expect("cube");
    run("develop.luts.import", json!({ "path": cube })).expect("LUT");
    let lut_names = |ui: &Harness| {
        ui.editor
            .luts
            .borrow()
            .entries()
            .iter()
            .map(|entry| (entry.group.clone(), entry.name.clone()))
            .collect::<Vec<_>>()
    };
    let luts_before = lut_names(&ui);
    assert_eq!(luts_before.len(), 1);

    let hooks = crate::worker::hooks();
    let hold = |on: bool| hooks.hold.store(on, Ordering::Release);
    let changes_refused = || {
        let preset = json!({ "name": "Look A 0", "group": "Pack A" });
        refused(
            "develop.preset.rename",
            json!({ "name": "Look A 0", "group": "Pack A", "to": "Look A 9" }),
        );
        refused("develop.preset.delete", preset.clone());
        refused("develop.preset.duplicate", preset.clone());
        refused("develop.preset.favourite", preset);
        refused(
            "develop.preset.import",
            json!({ "path": second.join("Look B 0.lrtemplate") }),
        );
        // Renaming or moving a LUT rewrites the presets that use it.
        refused(
            "develop.luts.rename",
            json!({ "name": "Teal", "to": "Teal 2" }),
        );
        refused(
            "develop.luts.rename",
            json!({ "name": "Teal", "to_group": "Moved" }),
        );
        assert_eq!(
            app.global::<ProblemState>().get_message(),
            "LUTs: an import is still running or stopping"
        );
        assert_eq!(lut_names(&ui), luts_before, "the LUT kept its name");
        // Library undo would remove Pack A while the import writes.
        run("library.undo", json!({})).expect("undo runs");
        assert_eq!(count("Pack A"), 3, "an earlier import stays");
        assert_eq!(
            status(),
            "Wait for the import to finish: it is still writing presets"
        );
    };

    // An earlier Import Presets, for Library undo.
    run("preset_import.open", json!({ "path": first })).expect("open A");
    crate::presets::pump_import(true);
    run("preset_import.import", Value::Null).expect("import A");
    crate::presets::pump_import(true);
    assert_eq!(count("Pack A"), 3);

    // Import Presets' review is read and open; the migration starts
    // writing: Import Presets' Import is refused.
    run("preset_import.open", json!({ "path": second })).expect("open B");
    crate::presets::pump_import(true);
    run("migrate.open", json!({ "path": backup })).expect("open migration");
    crate::migrate::pump(&ui.app, &ui.editor, true);
    hold(true);
    run("migrate.import", Value::Null).expect("migration writes");
    assert!(crate::presets::import_writing(&ui.editor));
    refused("preset_import.import", Value::Null);
    changes_refused();
    hold(false);
    crate::migrate::pump(&ui.app, &ui.editor, true);
    assert_eq!(count("Moved"), 3);
    assert_eq!(count("Pack B"), 0, "Import Presets wrote nothing meanwhile");

    // And the other way round: the migration's review is read and open;
    // Import Presets starts writing: the migration's Import is refused.
    run("migrate.open", json!({ "path": later })).expect("open the later one");
    crate::migrate::pump(&ui.app, &ui.editor, true);
    hold(true);
    run("preset_import.import", Value::Null).expect("Import Presets writes");
    assert!(crate::presets::import_writing(&ui.editor));
    refused("migrate.import", Value::Null);
    refused("migrate.open", json!({ "path": later }));
    changes_refused();
    hold(false);
    crate::presets::pump_import(true);
    assert_eq!(count("Pack B"), 3);
    assert_eq!(count("Later"), 0, "the migration wrote nothing meanwhile");
    assert!(!crate::presets::import_writing(&ui.editor));

    // Done: presets change again, and undo takes back Pack B.
    run(
        "develop.preset.rename",
        json!({ "name": "Look A 0", "group": "Pack A", "to": "Look A 9" }),
    )
    .expect("rename");
    run("library.undo", json!({})).expect("undo");
    assert_eq!(count("Pack B"), 0);
    assert_eq!(count("Pack A"), 3);
    run(
        "develop.luts.rename",
        json!({ "name": "Teal", "to": "Teal 2" }),
    )
    .expect("LUT rename");

    drop(installed);
    let _ = std::fs::remove_dir_all(&workspace);
}
