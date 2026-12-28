use super::*;

/// #32: the full window registers every command with its parameters, each
/// key binding fits its command, and running commands by id (as the menus,
/// keys and the control channel do) changes the same state.
pub(super) fn commands_are_listed_and_drive_the_library_and_develop() {
    require_raw_fixtures!(@three);
    use serde_json::{Value, json};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-commands-check-{}", std::process::id()));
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
    let installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);

    // Introspection: every bound command exists and its key's parameters
    // fit it; develop.set lists every develop control with its range.
    let listed = commands.describe();
    let listed = listed.as_array().expect("a list");
    let find = |id: &str| {
        listed
            .iter()
            .find(|command| command["id"] == id)
            .unwrap_or_else(|| panic!("{id} is not listed"))
    };
    for binding in commands.bindings() {
        assert!(commands.contains(binding.command), "{binding:?}");
        commands
            .check_binding(binding)
            .unwrap_or_else(|error| panic!("{binding:?}: {error}"));
    }
    for id in [
        "develop.set",
        "develop.reset",
        "edit.undo",
        "edit.redo",
        "cull.flag",
        "view.zoom",
        "nav.step",
        "crop.toggle",
        "crop.rotate",
        "settings.copy",
        "settings.paste",
        "settings.sync",
        "develop.reset_all",
        "develop.reset_geometry",
        "develop.update_process",
        "export.choose_folder",
        "export.start",
        "library.compare",
        "compare.end",
        "compare.develop",
        "compare.switch",
        "library.survey",
        "survey.end",
        "survey.develop",
        "survey.move",
        "survey.activate",
        "survey.remove",
        "view.develop",
        "view.loupe",
        "view.side_panel",
        "view.toggle_panels",
    ] {
        find(id);
    }
    let exposure = ControlId::EXPOSURE.as_str();
    let set = find("develop.set");
    let params = set["params"].as_array().expect("params");
    for spec in develop_settings::CONTROLS {
        assert!(
            params.iter().any(|param| param["name"] == spec.id.as_str()),
            "{} is a develop.set parameter",
            spec.id.as_str()
        );
    }
    let exposure_param = params
        .iter()
        .find(|param| param["name"] == exposure)
        .expect("exposure is a develop.set parameter");
    assert_eq!(
        (&exposure_param["min"], &exposure_param["max"]),
        (&json!(-5.0), &json!(5.0))
    );
    assert_eq!(find("edit.undo")["menu"], "Edit");
    assert!(
        find("cull.flag")["keys"]
            .as_array()
            .is_some_and(|keys| keys.len() == 15),
        "P, X and U in the grid, in Compare, in Survey, in the Loupe and in Develop"
    );
    // Shift+Tab hides every panel: a key that needs Shift says so.
    assert!(
        find("view.toggle_panels")["keys"]
            .as_array()
            .is_some_and(|keys| keys.iter().any(|key| key["shift"] == true)),
        "Shift+Tab is listed with Shift"
    );

    // The Library: open a folder by path, move, extend, cull, undo.
    run("library.open_folder", json!({ "path": fixtures })).expect("open folder");
    wait_for_grid(&mut ui, &library, 3);
    let ids = grid_ids(&library);
    let state_of = |index: usize| library.borrow().culling_of(&ids[index]).expect("culling");
    run("library.move", json!({ "to": "end" })).expect("move");
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    run("library.move", json!({ "to": "left", "extend": true })).expect("extend");
    assert_eq!(library.borrow().selection_ids(), ids[1..].to_vec());
    run("cull.flag", json!({ "flag": "pick" })).expect("pick");
    assert_eq!(
        (state_of(1).flag, state_of(2).flag),
        (Flag::Picked, Flag::Picked)
    );
    run("edit.undo", Value::Null).expect("undo in the grid");
    assert_eq!(state_of(1).flag, Flag::Unflagged, "the Library's step");
    run("library.collapse", Value::Null).expect("collapse");
    assert_eq!(library.borrow().selection_ids(), vec![ids[1].clone()]);
    assert_eq!(
        run("library.collapse", Value::Null),
        Err(commands::CommandError::Disabled("library.collapse".into()))
    );

    // Indices beyond the grid are refused, not ignored (#109).
    let failed = |result| matches!(result, Err(commands::CommandError::Failed { .. }));
    let invalid = |result| matches!(result, Err(commands::CommandError::InvalidParams { .. }));
    assert!(failed(run("library.select", json!({ "index": 3 }))));
    assert!(failed(run("nav.open", json!({ "index": 99 }))));
    assert_eq!(library.borrow().selection_ids(), vec![ids[1].clone()]);

    // The filter (#109): toggled or set by part, cleared first.
    let shown = || grid_ids(&library);
    let bar = || app.global::<LibraryState>().get_filter();
    run("cull.rate", json!({ "stars": 2 })).expect("rate");
    run("library.filter", json!({ "rating": 2, "on": true })).expect("set");
    run("library.filter", json!({ "rating": 2, "on": true })).expect("again");
    assert_eq!((shown(), bar().min_rating), (vec![ids[1].clone()], 2));
    assert!(failed(run("library.select", json!({ "index": 1 }))));
    run("library.select", json!({ "index": 0 })).expect("the shown photo");
    run("library.filter", json!({ "rating": 2 })).expect("toggle off");
    assert_eq!(shown(), ids);
    run("library.filter", json!({ "flag": "unflagged" })).expect("toggle on");
    run("library.filter", json!({ "flag": "pick" })).expect("toggle on");
    assert!(bar().unflagged && bar().picked && !bar().rejected);
    run("library.filter", json!({ "flag": "pick", "on": false })).expect("off");
    assert!(bar().unflagged && !bar().picked);
    run(
        "library.filter",
        json!({ "clear": true, "label": "red", "unreviewed": false }),
    )
    .expect("clear, then red");
    assert!(bar().red && !bar().unflagged && !bar().unreviewed);
    assert!(shown().is_empty());
    assert!(failed(run("library.select", json!({ "index": 0 }))));
    assert!(failed(run("library.filter", json!({}))));
    assert!(failed(run("library.filter", json!({ "on": true }))));
    assert!(failed(run("library.filter", json!({ "clear": false }))));
    assert!(invalid(run("library.filter", json!({ "rating": 6 }))));
    assert!(invalid(run("library.filter", json!({ "flag": "none" }))));
    assert!(invalid(run("library.filter", json!({ "label": "purple" }))));
    run("library.filter", json!({ "clear": true })).expect("clear");
    assert!(!bar().active);
    assert_eq!(shown(), ids);
    run("library.select", json!({ "index": 1 })).expect("select");
    assert_eq!(find("library.filter")["menu"], "View > Filter");

    // Develop-only commands refuse in the grid; parameters are checked
    // first.
    assert_eq!(
        run("develop.set", json!({ exposure: 1.0 })),
        Err(commands::CommandError::Disabled("develop.set".into()))
    );
    assert!(matches!(
        run("develop.set", json!({ exposure: 9.0 })),
        Err(commands::CommandError::InvalidParams { .. })
    ));
    assert!(matches!(
        run("no.such", Value::Null),
        Err(commands::CommandError::Unknown(_))
    ));

    // Develop: settings, one step per command, and the photo's history
    // behind Edit > Undo.
    run("library.open", Value::Null).expect("open in Develop");
    assert!(!app.global::<LibraryState>().get_active());
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    // Never rendered on a GPU, so nothing opens: enable the controls.
    app.set_controls_enabled(true);
    app.set_loading(false);
    run("develop.set", json!({ exposure: 0.75 })).expect("set exposure");
    assert_eq!((ui.exposure(), ui.steps()), (0.75, (1, 1)));
    run(
        "develop.set",
        json!({ exposure: 1.25, ControlId::TINT.as_str(): 12.0 }),
    )
    .expect("set two controls");
    assert_eq!((ui.exposure(), ui.steps()), (1.25, (2, 2)), "one step");
    run("edit.undo", Value::Null).expect("undo in Develop");
    assert_eq!((ui.exposure(), ui.steps()), (0.75, (1, 2)));
    run("edit.redo", Value::Null).expect("redo in Develop");
    run("develop.reset", json!({ "control": exposure })).expect("reset");
    assert_eq!((ui.exposure(), ui.steps()), (0.0, (3, 3)));
    // Controls added to the registry later (tone, color) come for free.
    run(
        "develop.set",
        json!({
            ControlId::CONTRAST.as_str(): 20.0,
            ControlId::VIBRANCE.as_str(): -15.0,
        }),
    )
    .expect("set tone and color");
    let committed = ui.editor.edits.borrow().document().committed().clone();
    let value = |id: ControlId| {
        develop_settings::control(id.as_str())
            .expect("a registered control")
            .get(&committed.adjustments)
    };
    assert_eq!(
        (
            value(ControlId::CONTRAST),
            value(ControlId::VIBRANCE),
            ui.steps()
        ),
        (20.0, -15.0, (4, 4))
    );
    run("develop.white_balance", json!({ "mode": "as_shot" })).expect("as shot");
    assert_eq!(
        ui.editor.edits.borrow().white_balance_mode(),
        develop_settings::WhiteBalanceMode::AsShot
    );
    run("crop.rotate", json!({ "clockwise": true })).expect("rotate");
    let turns = || {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .geometry
            .quarter_turns
    };
    assert_eq!(turns(), 1);
    // Perspective and distortion (#121) are registry controls too: one
    // step, and they travel in the geometry with the quarter turn.
    let (steps_before, _) = ui.steps();
    run(
        "develop.set",
        json!({
            ControlId::PERSPECTIVE_VERTICAL.as_str(): -40.0,
            ControlId::DISTORTION.as_str(): 20.0,
        }),
    )
    .expect("set perspective and distortion");
    let geometry = ui
        .editor
        .edits
        .borrow()
        .document()
        .committed()
        .adjustments
        .geometry;
    assert_eq!(geometry.warp_sliders(), [-40.0, 0.0, 20.0]);
    assert_eq!(
        (geometry.quarter_turns, ui.steps().0),
        (1, steps_before + 1)
    );
    assert!(matches!(
        run(
            "develop.set",
            json!({ ControlId::PERSPECTIVE_HORIZONTAL.as_str(): 101.0 })
        ),
        Err(commands::CommandError::InvalidParams { .. })
    ));
    run(
        "develop.reset",
        json!({ "control": ControlId::PERSPECTIVE_VERTICAL.as_str() }),
    )
    .expect("reset vertical");
    run(
        "develop.reset",
        json!({ "control": ControlId::DISTORTION.as_str() }),
    )
    .expect("reset distortion");
    assert_eq!(ui.editor.edits.borrow().geometry().warp_sliders(), [0.0; 3]);
    run("view.before", Value::Null).expect("before");
    assert!(app.global::<SettingsSync>().get_showing_before());
    run("view.before", Value::Null).expect("after");
    assert!(!app.global::<SettingsSync>().get_showing_before());

    // Zoom presets reach the view (stood in for here: no GPU).
    let presets = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&presets);
    app.global::<DevelopInput>()
        .on_preset(move |preset| log.borrow_mut().push(preset.to_string()));
    run("view.zoom", json!({ "preset": "full" })).expect("zoom");
    assert!(run("view.zoom", json!({ "preset": "huge" })).is_err());
    assert_eq!(*presets.borrow(), ["full"]);

    // Culling and stepping in Develop.
    run("cull.rate", json!({ "stars": 4 })).expect("rate");
    assert_eq!(state_of(1).rating, 4);
    run("nav.step", json!({ "delta": 1 })).expect("next");
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    run("nav.step", json!({ "delta": -1 })).expect("previous");
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    app.set_controls_enabled(true);
    // A key runs the same command.
    app.invoke_focus_current();
    ui.key('7');
    assert_eq!(state_of(1).color_label, ColorLabel::Yellow);

    // Settings and export open their dialogs; a second Export… refuses
    // while one is open.
    run("settings.copy", Value::Null).expect("copy");
    assert!(app.global::<SettingsSync>().get_dialog_open());
    app.global::<SettingsSync>().invoke_cancel();
    run("export.open", Value::Null).expect("export dialog");
    assert!(app.global::<ExportState>().get_dialog_open());
    assert_eq!(
        run("export.open", Value::Null),
        Err(commands::CommandError::Disabled("export.open".into()))
    );
    app.global::<ExportState>().invoke_close_dialog();

    // A dialog closing over Settings (#423) gives the keys back to
    // Settings, not to the view hidden under it.
    let view = app.global::<LayoutState>().get_view();
    let (rating, flag) = (state_of(1).rating, state_of(1).flag);
    run("app.settings", json!({ "shown": true })).expect("settings");
    ui.render();
    run("export.open", Value::Null).expect("export over Settings");
    app.global::<ExportState>().invoke_close_dialog();
    ui.render();
    ui.key('5');
    ui.key('x');
    assert_eq!(state_of(1).rating, rating);
    assert_eq!(state_of(1).flag, flag);
    assert_eq!(crate::preferences::inspect()["visible"], true);
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(crate::preferences::inspect()["visible"], false);
    assert_eq!(app.global::<LayoutState>().get_view(), view);

    run("view.grid", Value::Null).expect("grid");
    assert!(app.global::<LibraryState>().get_active());

    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// View ▸ Before / After shows a check mark while the before look
/// shows, whether the menu or the Y key (or its \ alias) toggled it
/// (#111, #106): activating a checkable item must not leave its check mark
/// behind.
pub(super) fn before_after_menu_check_mark_follows_menu_and_key() {
    use i_slint_core::window::WindowInner;

    let workspace =
        std::env::temp_dir().join(format!("desktop-before-menu-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    const TITLE: &str = "Before / After  (Y)";
    let checked = |ui: &mut Harness| {
        let (_, checked) = menu_item(ui, "View", TITLE);
        WindowInner::from_pub(ui.app.window()).close_all_popups();
        ui.render();
        checked
    };
    let showing = |ui: &Harness| ui.app.global::<SettingsSync>().get_showing_before();
    let choose = |ui: &mut Harness| {
        let (at, _) = menu_item(ui, "View", TITLE);
        ui.click(at.x, at.y);
        ui.render();
    };
    assert!(!showing(&ui));
    assert!(!checked(&mut ui));

    choose(&mut ui);
    assert!(showing(&ui), "the menu shows the before look");
    assert!(checked(&mut ui));
    ui.key('y');
    ui.render();
    assert!(!showing(&ui), "Y shows the edit again");
    assert!(!checked(&mut ui), "the check mark follows the key");

    ui.key('\\');
    ui.render();
    assert!(showing(&ui));
    assert!(checked(&mut ui), "the check mark follows the key");
    choose(&mut ui);
    assert!(!showing(&ui), "the menu shows the edit again");
    assert!(!checked(&mut ui));
    choose(&mut ui);
    assert!(showing(&ui));
    assert!(checked(&mut ui));

    // An edit ends the before look, and the check mark goes with it.
    let exposure = ControlId::EXPOSURE.as_str();
    ui.app.invoke_control_changed(exposure.into(), 1.0);
    ui.app.invoke_control_released(exposure.into());
    ui.render();
    assert!(!showing(&ui), "editing shows the edit");
    assert!(!checked(&mut ui));
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(command_checks;
    commands_are_listed_and_drive_the_library_and_develop,
    before_after_menu_check_mark_follows_menu_and_key,
);
