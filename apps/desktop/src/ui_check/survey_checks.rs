use super::*;

pub(super) fn survey_keys_clicks_culling_removal_develop_and_back() {
    use crate::control::widgets;
    use slint::Model;

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-survey-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let survey = app.global::<SurveyState>();
    let commands = Rc::clone(&ui.editor.commands);
    let ids = grid_ids(&library);
    let surveyed = |library: &RefCell<LibraryController>| library.borrow().survey_photos().to_vec();
    let active = |library: &RefCell<LibraryController>| library.borrow().survey_active();
    let culling_of = |index: usize| library.borrow().culling_of(&ids[index]).expect("culling");
    let sharp = |_: &Harness, library: &LibraryController| {
        library
            .survey_report()
            .is_some_and(|report| report["sharp"] == true)
    };

    // N surveys the selection (all three photos), N-up in the grid's
    // place; the photo that was current is active.
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::End.into());
    assert_eq!(library.borrow().selection_ids().len(), 3);
    assert!(commands.is_enabled("library.survey"));
    ui.key('n');
    ui.render();
    assert!(survey.get_active());
    assert!(library.borrow().surveying());
    assert!(state.get_active(), "a Library view");
    assert_eq!(layout::View::of(&app), layout::View::Library);
    assert_eq!(surveyed(&library), ids);
    assert_eq!(active(&library), Some(ids[2].clone()));
    assert_eq!(survey.get_count(), 3);
    assert_eq!(survey.get_label(), "Survey  ·  3 photos");
    assert!(!commands.is_enabled("library.survey"));
    assert!(!commands.is_enabled("library.move"));
    assert!(!commands.is_enabled("library.compare"));
    assert!(commands.is_enabled("view.grid"));
    wait_for(&mut ui, &library, "sharp survey previews", sharp);

    // The tiles fit the stage side by side, apart, each photo fitted in
    // its cell; the previews are sized to them, not the grid's thumbnails.
    let report = library.borrow().survey_report().expect("report");
    let stage = (
        report["stage"]["width"].as_f64().unwrap(),
        report["stage"]["height"].as_f64().unwrap(),
    );
    assert!(stage.0 > 800.0 && stage.1 > 500.0, "{stage:?}");
    assert_eq!(report["count"], 3);
    let rect = |value: &serde_json::Value| {
        [
            value["x"].as_f64().unwrap(),
            value["y"].as_f64().unwrap(),
            value["width"].as_f64().unwrap(),
            value["height"].as_f64().unwrap(),
        ]
    };
    let cells: Vec<[f64; 4]> = (0..3)
        .map(|index| rect(&survey_tile(&library, index)["cell"]))
        .collect();
    for (index, cell) in cells.iter().enumerate() {
        assert!(cell[0] >= 0.0 && cell[1] >= 0.0, "{cell:?}");
        assert!(cell[0] + cell[2] <= stage.0 + 1.0 && cell[1] + cell[3] <= stage.1 + 1.0);
        let image = rect(&survey_tile(&library, index)["image"]);
        assert!(image[0] >= cell[0] - 1.0 && image[0] + image[2] <= cell[0] + cell[2] + 1.0);
        let tile = survey_tile(&library, index);
        assert_eq!(tile["sharp"], true, "{tile}");
        let long_edge = tile["long_edge_px"].as_f64().unwrap();
        let pixels = tile["pixels"].as_array().expect("pixels");
        let longest = pixels[0].as_f64().unwrap().max(pixels[1].as_f64().unwrap());
        assert!(longest + 1.0 >= long_edge.min(1024.0), "{tile}");
        for other in &cells[index + 1..] {
            let apart = cell[0] + cell[2] <= other[0] + 1.0
                || other[0] + other[2] <= cell[0] + 1.0
                || cell[1] + cell[3] <= other[1] + 1.0
                || other[1] + other[3] <= cell[1] + 1.0;
            assert!(apart, "{cell:?} {other:?}");
        }
    }
    let tiles = survey.get_tiles();
    assert_eq!(tiles.row_count(), 3);
    assert!(tiles.iter().all(|tile| tile.has_image));
    assert!(tiles.iter().filter(|tile| tile.active).count() == 1);

    // Every tile, its × and the header buttons are named and have ids.
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    for id in [
        "survey",
        "survey.0",
        "survey.1",
        "survey.2",
        "survey.remove.0",
        "survey.remove.2",
        "survey.remove",
        "survey.develop",
        "survey.done",
    ] {
        widgets::find(&app, id).unwrap_or_else(|error| panic!("{error}"));
    }
    let tile = widgets::find(&app, "survey.2").expect("tile");
    assert_eq!(tile.role.as_deref(), Some("listitem"));
    assert!(tile.to_json().to_string().contains(".RAF") || tile.label.is_some());
    assert!(widgets::find(&app, "grid").is_err(), "the grid is hidden");
    ui.snapshot("survey-1-three");

    // The active photo has the accent outline, in both themes.
    for theme in ["warm", "graphite"] {
        commands
            .execute("appearance.theme", &serde_json::json!({ "name": theme }))
            .expect("theme");
        ui.render();
        let accent = app.global::<Palette>().get_accent();
        let origin = widgets::find(&app, "survey").expect("survey").rect();
        let image = rect(&survey_tile(&library, 2)["image"]);
        let (x, y) = (
            (origin.0 as f64 + image[0] + image[2] / 2.0) as u32,
            (origin.1 as f64 + image[1] - 1.0) as u32,
        );
        assert_eq!(
            ui.pixel(x, y),
            (accent.red(), accent.green(), accent.blue()),
            "{theme} outline"
        );
    }

    // The arrows move the active photo; Home and End go to the ends.
    ui.press_key(Key::Home);
    assert_eq!(active(&library), Some(ids[0].clone()));
    ui.press_key(Key::RightArrow);
    assert_eq!(active(&library), Some(ids[1].clone()));
    assert_eq!(survey.get_active_index(), 1);
    ui.press_key(Key::End);
    assert_eq!(active(&library), Some(ids[2].clone()));
    ui.press_key(Key::RightArrow);
    assert_eq!(active(&library), Some(ids[2].clone()), "the end");
    ui.press_key(Key::LeftArrow);
    assert_eq!(active(&library), Some(ids[1].clone()));
    commands
        .execute("survey.move", &serde_json::json!({ "to": "home" }))
        .expect("move");
    assert_eq!(active(&library), Some(ids[0].clone()));
    commands
        .execute("survey.move", &serde_json::json!({ "to": "right" }))
        .expect("move");

    // The culling keys cull only the active photo, as in the grid; Shift
    // moves on to the next.
    ui.key('p');
    assert_eq!(culling_of(1).flag, Flag::Picked);
    assert_eq!(culling_of(0).flag, Flag::Unflagged);
    assert_eq!(culling_of(2).flag, Flag::Unflagged);
    ui.key('3');
    assert_eq!(culling_of(1).rating, 3);
    ui.key('6');
    assert_eq!(culling_of(1).color_label, ColorLabel::Red);
    assert_eq!(survey.get_tiles().row_data(1).expect("tile").flag, 1);
    assert_eq!(survey.get_tiles().row_data(1).expect("tile").rating, 3);
    assert_eq!(survey_tile(&library, 1)["culling"]["flag"], "pick");
    assert_eq!(active(&library), Some(ids[1].clone()), "no advance");
    ui.shortcut(&[Key::Shift], 'x');
    assert_eq!(culling_of(1).flag, Flag::Rejected);
    assert_eq!(active(&library), Some(ids[2].clone()), "Shift advances");
    commands
        .execute(
            "cull.flag",
            &serde_json::json!({ "flag": "pick", "advance": false }),
        )
        .expect("cull");
    assert_eq!(culling_of(2).flag, Flag::Picked);
    ui.key('u');
    assert_eq!(culling_of(2).flag, Flag::Unflagged);
    // A rejected photo stays in the survey, dimmed.
    assert_eq!(surveyed(&library).len(), 3);
    assert_eq!(survey.get_tiles().row_data(1).expect("tile").flag, -1);

    // A click on a tile makes it active.
    let tile = widgets::find(&app, "survey.0").expect("tile");
    let at = tile.point(0.5, 0.5);
    ui.click(at.x, at.y);
    ui.render();
    assert_eq!(active(&library), Some(ids[0].clone()));
    commands
        .execute("survey.activate", &serde_json::json!({ "index": 2 }))
        .expect("activate");
    assert_eq!(active(&library), Some(ids[2].clone()));
    assert!(
        commands
            .execute("survey.activate", &serde_json::json!({ "index": 7 }))
            .is_err()
    );
    ui.press_key(Key::Home);

    // `/` takes the active photo out of the survey; it stays selected.
    ui.key('/');
    assert_eq!(surveyed(&library), vec![ids[1].clone(), ids[2].clone()]);
    assert_eq!(active(&library), Some(ids[1].clone()));
    assert_eq!(survey.get_count(), 2);
    assert_eq!(library.borrow().selection_ids().len(), 3);
    // So does a tile's × (here the second's), by click as by ui.click.
    ui.render();
    click_id(&mut ui, "survey.remove.1");
    assert_eq!(surveyed(&library), vec![ids[1].clone()]);
    assert!(
        commands
            .execute("survey.remove", &serde_json::json!({ "index": 3 }))
            .is_err()
    );
    // One photo left: it fills the stage, fitted.
    ui.render();
    let cell = rect(&survey_tile(&library, 0)["cell"]);
    assert!(
        cell[2] > stage.0 * 0.9 && cell[3] > stage.1 * 0.9,
        "{cell:?}"
    );
    assert_eq!(survey.get_label(), "Survey  ·  1 photo");

    // Esc returns to the grid with the selection it had, the active photo
    // current.
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!survey.get_active());
    assert!(!library.borrow().surveying());
    assert!(state.get_active());
    assert_eq!(library.borrow().selection_ids(), ids);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    assert!(widgets::find(&app, "grid").is_ok());
    assert!(widgets::find(&app, "survey.0").is_err());
    assert_eq!(survey.get_tiles().row_count(), 0);

    // G and N end it too; the View menu's Survey runs the same command.
    ui.key('n');
    assert_eq!(surveyed(&library), ids);
    assert_eq!(active(&library), Some(ids[1].clone()));
    ui.key('g');
    assert!(!survey.get_active());
    app.global::<Commands>()
        .invoke_run("library.survey".into(), "".into());
    assert!(survey.get_active());
    ui.key('n');
    assert!(!survey.get_active());
    ui.key('n');
    commands
        .execute("view.grid", &serde_json::Value::Null)
        .expect("grid");
    assert!(!survey.get_active());

    // Backspace and Delete remove as `/` does; removing the last photo
    // returns to the grid.
    ui.key('n');
    ui.press_key(Key::Backspace);
    ui.press_key(Key::Delete);
    assert_eq!(surveyed(&library).len(), 1);
    ui.key('/');
    assert!(!survey.get_active());
    assert!(state.get_active());
    assert_eq!(library.borrow().selection_ids(), ids);

    // D opens the active photo in Develop; the survey's photos stay
    // selected, and G comes back to them.
    ui.key('n');
    ui.press_key(Key::Home);
    ui.key('d');
    assert!(!survey.get_active());
    assert!(!state.get_active());
    assert_eq!(layout::View::of(&app), layout::View::Develop);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[0]));
    assert_eq!(library.borrow().selection_ids(), ids);
    ui.key('g');
    ui.render();
    assert!(state.get_active());
    assert_eq!(library.borrow().selected_id(), Some(&ids[0]));
    ui.key('n');
    assert_eq!(surveyed(&library), ids);
    // The header's Develop button does the same.
    click_id(&mut ui, "survey.develop");
    assert!(!state.get_active());
    assert!(!survey.get_active());
    ui.key('g');
    ui.render();

    // One selected photo surveys alone, fitted (no Develop-style zoom).
    ui.press_key(Key::Home);
    assert_eq!(library.borrow().selection_ids().len(), 1);
    ui.key('n');
    assert_eq!(surveyed(&library), vec![ids[0].clone()]);
    ui.key('g');

    // With nothing in the grid, N does nothing.
    commands
        .execute("library.filter", &serde_json::json!({ "flag": "pick" }))
        .expect("filter");
    ui.render();
    assert_eq!(library.borrow().shown_count(), 0);
    assert!(!commands.is_enabled("library.survey"));
    ui.key('n');
    assert!(!survey.get_active());
    commands
        .execute("library.filter", &serde_json::json!({ "clear": true }))
        .expect("filter");

    // Shift+Tab hides the header in the survey too, and brings it back.
    ui.press_key(Key::Home);
    ui.key('n');
    ui.render();
    ui.press_key(Key::Backtab);
    ui.render();
    assert!(!app.global::<LayoutState>().get_header());
    ui.press_key(Key::Backtab);
    ui.render();
    assert!(app.global::<LayoutState>().get_header());
    ui.press_key(Key::Escape);

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(survey_checks;
    survey_keys_clicks_culling_removal_develop_and_back,
);
