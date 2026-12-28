use super::*;

pub(super) fn develop_panel_drag_reset_and_undo_redo_end_to_end() {
    let workspace = std::env::temp_dir().join(format!("desktop-ui-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    ui.snapshot("1-neutral");
    let (x, y) = ui.slider_row();

    // A drag previews live and records nothing until it is released.
    ui.press(x, y);
    for offset in [10.0, 25.0, 40.0] {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x + offset, y),
        });
        assert_eq!(ui.steps(), (0, 0), "no step while dragging");
    }
    let dragged = ui.live_exposure();
    assert!(
        dragged > 0.5,
        "relative drag moved the live value: {dragged}"
    );
    assert_eq!(ui.exposure(), 0.0, "not committed during the drag");
    ui.release(x + 40.0, y);
    assert_eq!(ui.steps(), (1, 1), "drag = one step");
    assert_eq!(ui.exposure(), dragged);
    assert_eq!(ui.app.get_undo_label(), "Undo Exposure");
    assert!(ui.app.get_can_undo());
    ui.snapshot("2-dragged");

    // A click without movement records nothing.
    ui.wait(2_000);
    ui.press(x, y);
    ui.wait(40);
    ui.release(x, y);
    assert_eq!(ui.steps(), (1, 1));

    // A second click soon after makes a double-click: reset as one step.
    ui.wait(80);
    ui.press(x, y);
    ui.wait(40);
    ui.release(x, y);
    assert_eq!(ui.steps(), (2, 2), "reset = one step");
    assert_eq!(ui.exposure(), 0.0);
    assert_eq!(ui.app.get_undo_label(), "Undo Reset Exposure");
    ui.snapshot("3-reset");

    ui.wait(2_000);
    // Cmd/Ctrl-Z undoes the reset; Shift-Cmd/Ctrl-Z redoes it.
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(ui.steps(), (1, 2), "undo shortcut");
    assert_eq!(ui.exposure(), dragged, "undo restores the exact value");
    assert!(ui.app.get_can_redo());
    ui.snapshot("4-undone");
    ui.shortcut(&[Key::Control, Key::Shift], 'Z');
    assert_eq!(ui.steps(), (2, 2), "redo shortcut");
    assert_eq!(ui.exposure(), 0.0);
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(ui.steps(), (1, 2));

    // Arrow keys on the focused slider: one step per key release.
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::RightArrow.into(),
    });
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::RightArrow.into(),
    });
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::RightArrow.into(),
    });
    assert_eq!(
        ui.steps(),
        (2, 2),
        "held arrow key = one step; redo dropped"
    );
    assert!(!ui.app.get_can_redo(), "a new edit drops the redo branch");
    let after_keys = ui.exposure();
    assert!((after_keys - (dragged + 0.2)).abs() < 1e-4, "{after_keys}");

    drop(ui);
    // History survives reopening the catalog.
    let reopened = EditController::open(&catalog, &source);
    assert_eq!(
        reopened
            .document()
            .committed()
            .adjustments
            .light
            .exposure_ev,
        after_keys
    );
    let history = reopened.document().history();
    assert_eq!((history.cursor(), history.len()), (2, 2));
    assert_ne!(reopened.document().committed(), &DevelopSettings::default());
    let _ = std::fs::remove_dir_all(&workspace);
}

pub(super) fn white_balance_menu_eyedropper_key_and_escape() {
    let workspace = std::env::temp_dir().join(format!("desktop-wb-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    let app = ui.app.clone_strong();
    let state = app.global::<WhiteBalanceState>();
    assert_eq!(state.get_modes().row_count(), WhiteBalanceMode::ALL.len());
    assert_eq!(state.get_mode_index(), 0);

    // A menu choice is one step and shows the preset's values.
    state.invoke_mode_selected(2);
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.app.get_undo_label(), "Undo White Balance: Daylight");
    assert_eq!(state.get_mode_index(), 2);
    let temperature = ui
        .editor
        .controls
        .iter()
        .find(|row| row.id == "white_balance.temperature")
        .expect("temperature row");
    assert!(!temperature.is_default);
    assert!(
        temperature.display.ends_with(" K"),
        "{}",
        temperature.display
    );
    ui.snapshot("wb-daylight");

    // W arms the eyedropper, Esc disarms it without leaving Develop, and W
    // toggles.
    ui.key('w');
    assert!(state.get_picking());
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::Escape.into(),
    });
    assert!(!state.get_picking());
    assert!(
        !ui.app.global::<LibraryState>().get_active(),
        "still in Develop"
    );
    ui.key('W');
    assert!(state.get_picking());
    ui.key('w');
    assert!(!state.get_picking());

    // Undo returns to As Shot.
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(state.get_mode_index(), 0);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Presence's Detail disclosure (#172): closed by default, so the panel
/// keeps its 13" fit; open, Texture ▸ Threshold and Clarity ▸ Size show as
/// shorter rows beneath the controls they refine, their sliders aligned
/// with the others. Closed again, a change it hides lights it. Before
/// process 9 they are disabled and the first offers Update to Current
/// Process.
pub(super) fn presence_detail_disclosure_shows_threshold_and_size_beneath_their_controls() {
    use crate::control::widgets;
    use catalog_sqlite::EditCatalog;
    use develop_settings::{EditDocument, EditHistory, ProcessVersion};
    const TOGGLE: &str = "develop.section.presence_detail";
    const SUB: [&str; 2] = [
        "slider.detail.texture_threshold",
        "slider.detail.clarity_size",
    ];
    let workspace =
        std::env::temp_dir().join(format!("desktop-presence-detail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let run = |ui: &Harness, command: &str, params: &str| {
        let params: serde_json::Value = serde_json::from_str(params).expect("params");
        ui.editor.commands.execute(command, &params).expect(command);
    };

    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    for id in SUB {
        assert!(widgets::find(&ui.app, id).is_err(), "{id} starts hidden");
    }
    let toggle = scroll_panel_to(&mut ui, TOGGLE).to_json();
    assert_eq!(
        (&toggle["role"], &toggle["label"], &toggle["expanded"]),
        (&"button".into(), &"Detail".into(), &false.into()),
        "{toggle}"
    );
    click_widget(&mut ui, TOGGLE);
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    let order = [
        "slider.detail.texture",
        SUB[0],
        "slider.detail.clarity",
        SUB[1],
    ]
    .map(|id| rect(&ui, id));
    for pair in order.windows(2) {
        assert_eq!((pair[0].0, pair[0].2), (pair[1].0, pair[1].2), "aligned");
        assert!(pair[0].1 < pair[1].1, "in order: {order:?}");
    }
    assert!(order[1].3 < order[0].3, "a sub-control's row is shorter");
    assert_eq!(
        widgets::find(&ui.app, TOGGLE).expect("toggle").to_json()["expanded"],
        true
    );
    for id in SUB {
        assert_eq!(
            widgets::find(&ui.app, id).expect(id).to_json()["enabled"],
            true
        );
    }
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    run(
        &ui,
        "develop.set",
        r#"{"detail.texture": 40, "detail.clarity_size": 80}"#,
    );
    ui.render();
    for theme in ["graphite", "warm"] {
        run(&ui, "appearance.theme", &format!(r#"{{"name":"{theme}"}}"#));
        ui.snapshot(&format!("presence-detail-open-{theme}"));
    }

    // Closed, the change it hides lights it.
    click_widget(&mut ui, TOGGLE);
    for id in SUB {
        assert!(widgets::find(&ui.app, id).is_err(), "{id} hidden again");
    }
    let toggle = widgets::find(&ui.app, TOGGLE).expect("toggle").to_json();
    assert!(
        toggle["description"]
            .as_str()
            .is_some_and(|text| text.contains("changed")),
        "{toggle}"
    );
    ui.snapshot("presence-detail-closed-warm");

    // Under process 7 they are disabled; Threshold offers the update.
    let older = workspace.join("older.pef");
    std::fs::write(&older, b"raw").expect("source");
    {
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        let photo = edits.photo_for_source(&older).expect("photo");
        let document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V7,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        );
        edits.save(&photo, &document).expect("save");
    }
    ui.open(&older);
    run(
        &ui,
        "develop.section",
        r#"{"section":"presence_detail","expanded":true}"#,
    );
    let threshold = scroll_panel_to(&mut ui, SUB[1]);
    assert_eq!(threshold.to_json()["enabled"], false);
    assert_eq!(
        widgets::find(&ui.app, SUB[0]).expect("threshold").to_json()["enabled"],
        false
    );
    let button = widgets::find(&ui.app, "develop.update_process")
        .expect("the Update button")
        .to_json();
    assert_eq!(button["label"], "Update to Current Process", "{button}");
    assert!(
        widgets::find(&ui.app, "develop.update_process#2").is_err(),
        "one Update button"
    );
    assert_eq!(
        widgets::find(&ui.app, "slider.detail.texture")
            .expect("texture")
            .to_json()["enabled"],
        true
    );
    // The pointer leaves the panel, so no tooltip covers it.
    ui.dispatch(WindowEvent::PointerExited);
    ui.render();
    for theme in ["graphite", "warm"] {
        run(&ui, "appearance.theme", &format!(r#"{{"name":"{theme}"}}"#));
        ui.snapshot(&format!("presence-detail-process-7-{theme}"));
    }
    // The button runs `develop.update_process` (SettingsSync, covered by
    // update_process_enables_sharpening_keeps_the_edits_and_undoes).
    ui.editor.edits.borrow_mut().update_process();
    ui.editor.sync_ui(&ui.app);
    ui.render();
    for id in SUB {
        assert_eq!(
            widgets::find(&ui.app, id).expect(id).to_json()["enabled"],
            true,
            "{id}"
        );
    }
    assert!(widgets::find(&ui.app, "develop.update_process").is_err());
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A mask's Presence rows (#198 step 4) follow the global ones: under
/// process 5 they are disabled and their heading says which process they
/// need; after Update to Current Process they are enabled.
pub(super) fn mask_presence_rows_need_process_six() {
    use crate::control::widgets;
    use catalog_sqlite::EditCatalog;
    use develop_settings::{EditDocument, EditHistory, ProcessVersion};
    let workspace =
        std::env::temp_dir().join(format!("desktop-mask-presence-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    {
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        let photo = edits.photo_for_source(&source).expect("photo");
        let document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V5,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        );
        edits.save(&photo, &document).expect("save");
    }
    let mut ui = Harness::new(&catalog, &source);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    assert_eq!(
        ui.editor.edits.borrow().process_version(),
        ProcessVersion::V5
    );
    let commands = Rc::clone(&ui.editor.commands);
    commands
        .execute("develop.mask.add", &serde_json::json!({ "kind": "radial" }))
        .expect("add");
    ui.render();
    click_widget(&mut ui, "develop.masks");
    assert!(ui.app.global::<MaskState>().get_active());
    let enabled =
        |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).to_json()["enabled"] == true;
    for id in ["slider.mask.texture", "slider.mask.clarity"] {
        assert!(!enabled(&ui, id), "{id} needs process 6");
    }
    assert!(enabled(&ui, "slider.mask.exposure"));
    let notes = widgets::list(&ui.app)
        .into_iter()
        .filter(|widget| widget.label.as_deref() == Some("Needs process 6"))
        .count();
    assert_eq!(notes, 1, "the Presence heading says so");

    // As `develop.update_process` does (SettingsSync), with the tool open.
    let change = ui.editor.edits.borrow_mut().update_process();
    ui.editor.apply(Ok(change));
    ui.render();
    for id in ["slider.mask.texture", "slider.mask.clarity"] {
        assert!(enabled(&ui, id), "{id} under the latest process");
    }
    assert!(
        widgets::list(&ui.app)
            .into_iter()
            .all(|widget| widget.label.as_deref() != Some("Needs process 6"))
    );
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The eyedropper's Pick button shows whether picking is armed however it
/// was armed or ended (#113): a checkable `Button` sets its own `checked`
/// on click, which ended a one-way binding to `WhiteBalanceState.picking`.
pub(super) fn white_balance_pick_button_follows_keys_and_clicks() {
    const PICK: &str = "develop.white_balance.pick";
    let workspace =
        std::env::temp_dir().join(format!("desktop-wb-pick-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let app = ui.app.clone_strong();
    let state = app.global::<WhiteBalanceState>();
    let follows = |ui: &mut Harness, picking: bool, how: &str| {
        ui.render();
        assert_eq!(state.get_picking(), picking, "{how}: picking");
        assert_eq!(
            widget_checked(ui, PICK),
            picking,
            "{how}: the button follows"
        );
    };
    follows(&mut ui, false, "at first");

    click_widget(&mut ui, PICK);
    follows(&mut ui, true, "clicking Pick");
    ui.press_key(Key::Escape);
    follows(&mut ui, false, "Esc after clicking Pick");

    click_widget(&mut ui, PICK);
    follows(&mut ui, true, "clicking Pick again");
    ui.key('w');
    follows(&mut ui, false, "W after clicking Pick");
    ui.key('w');
    follows(&mut ui, true, "W");
    click_widget(&mut ui, PICK);
    follows(&mut ui, false, "clicking Pick after W");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Black & White (#130): its button, the Photo menu item and the filter
/// menu follow the photo however it changed — a click, the menu, a filter,
/// a mix slider, undo — and each change is one step that keeps the mix.
pub(super) fn black_white_button_menu_and_filter_follow_the_photo() {
    use crate::control::widgets;
    use develop_settings::{BlackWhiteAdjustments, BlackWhiteFilter};
    use i_slint_core::window::WindowInner;
    const TOGGLE: &str = "develop.black_white.enabled";
    let workspace = std::env::temp_dir().join(format!("desktop-bw-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let app = ui.app.clone_strong();
    let state = app.global::<BlackWhiteState>();
    let black_white = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .black_white
            .clone()
    };
    let menu_checked = |ui: &mut Harness| {
        let (_, checked) = menu_item(ui, "Photo", "Black & White");
        WindowInner::from_pub(ui.app.window()).close_all_popups();
        ui.render();
        checked
    };
    let follows = |ui: &mut Harness, on: bool, filter: &str, how: &str| {
        ui.render();
        assert_eq!(black_white(ui).enabled, on, "{how}: the photo");
        assert_eq!(widget_checked(ui, TOGGLE), on, "{how}: the button");
        assert_eq!(menu_checked(ui), on, "{how}: the menu item");
        assert_eq!(
            widgets::find(&ui.app, "slider.black_white.red").is_ok(),
            on,
            "{how}: the mix sliders show while on"
        );
        let filters = state.get_filters();
        let index = state.get_filter_index() as usize;
        assert_eq!(
            filters.row_data(index).map(|label| label.to_string()),
            Some(filter.to_owned()),
            "{how}: the filter menu"
        );
        // "Custom" is offered only while the mix matches no preset.
        assert_eq!(filters.row_count(), if filter == "Custom" { 7 } else { 6 });
    };
    let run = |ui: &Harness, command: &str, params: &str| {
        ui.app
            .global::<Commands>()
            .invoke_run(command.into(), params.into());
    };
    // The row fits the panel like White Balance's menu and Pick button,
    // measured before scrolling, which may take White Balance out of view.
    let right = |ui: &Harness, id: &str| {
        let (x, _, width, _) = widgets::find(&ui.app, id).expect(id).rect();
        x + width
    };
    ui.render();
    let (wb_left, ..) = widgets::find(&ui.app, "develop.white_balance.mode")
        .expect("mode")
        .rect();
    let wb_right = right(&ui, "develop.white_balance.pick");
    scroll_panel_to(&mut ui, TOGGLE);
    follows(&mut ui, false, "Neutral", "at first");
    let (left, ..) = widgets::find(&ui.app, TOGGLE).expect("toggle").rect();
    assert_eq!(left, wb_left);
    assert!(
        right(&ui, "develop.black_white.filter") <= wb_right + 0.5,
        "the filter menu ends inside the panel"
    );

    click_widget(&mut ui, TOGGLE);
    follows(&mut ui, true, "Neutral", "clicking the button");
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.app.get_undo_label(), "Undo Black & White");

    run(&ui, "develop.black_white_filter", r#"{"filter":"red"}"#);
    follows(&mut ui, true, "Red Filter", "the Red filter");
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(ui.app.get_undo_label(), "Undo Black & White: Red Filter");
    let red = BlackWhiteAdjustments::with_filter(BlackWhiteFilter::Red);
    assert_eq!(black_white(&ui), red);

    // A drag on a mix slider is one step to a custom mix.
    let slider = scroll_panel_to(&mut ui, "slider.black_white.green");
    let from = slider.point(0.5, 0.5);
    let to = LogicalPosition::new(from.x + 30.0, from.y);
    for (delay, event) in widgets::drag(from, to, PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    follows(&mut ui, true, "Custom", "a mix slider");
    assert_eq!(ui.steps(), (3, 3));
    assert_eq!(ui.app.get_undo_label(), "Undo Green");
    let green = black_white(&ui).green;
    assert!(green > red.green + 5.0, "green {green}");
    scroll_panel_to(&mut ui, TOGGLE);

    // Off keeps the mix, so on again shows the same black & white.
    let (at, _) = menu_item(&mut ui, "Photo", "Black & White");
    ui.click(at.x, at.y);
    follows(&mut ui, false, "Custom", "the menu item");
    assert_eq!(black_white(&ui).green, green, "the mix is kept");
    assert_eq!(ui.steps(), (4, 4));

    ui.shortcut(&[Key::Control], 'z');
    follows(&mut ui, true, "Custom", "undoing off");
    ui.shortcut(&[Key::Control], 'z');
    follows(&mut ui, true, "Red Filter", "undoing the slider");
    click_widget(&mut ui, TOGGLE);
    follows(&mut ui, false, "Red Filter", "clicking the button off");
    assert_eq!(ui.steps(), (3, 3), "the redo branch is replaced");

    // A slider turns black & white on; a filter does too.
    run(&ui, "develop.set", r#"{"black_white.blue": -20}"#);
    follows(&mut ui, true, "Custom", "a slider while off");
    run(&ui, "develop.black_white", r#"{"enabled":false}"#);
    run(&ui, "develop.black_white_filter", r#"{"filter":"yellow"}"#);
    follows(&mut ui, true, "Yellow Filter", "a filter while off");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The photo's LUT in the LUTs section (#81, #368, #437): it starts
/// collapsed and names the photo's LUT; without one it shows no LUT
/// settings; its switch is the LUT's; an import copies the file into the app's LUTs folder and applies it
/// as one step; the strength slider (a drag is one step), the input menu,
/// undo, × and Reset All follow; a LUT whose file is missing keeps its
/// reference, warns, and comes back when the same file is imported again.
pub(super) fn lut_section_imports_chooses_weakens_and_warns_when_missing() {
    use crate::control::widgets;
    use develop_settings::luts;
    use image_domain::Lut3d;
    let workspace = std::env::temp_dir().join(format!("desktop-lut-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let root = workspace.join("user");
    // A channel swap, and a second LUT only imported later.
    let swap = Lut3d::from_fn(5, |[r, g, b]| [b, r, g]).expect("swap");
    let swap_path = workspace.join("Swap Look.cube");
    std::fs::write(&swap_path, swap.with_title("Swap").to_cube()).expect("cube");
    let later = Lut3d::from_fn(3, |[r, g, b]| [r * 0.5, g, b])
        .expect("later")
        .to_cube();
    let later_id = luts::id_of(later.as_bytes());
    let later_path = workspace.join("ETERNA F-Log2.cube");
    std::fs::write(&later_path, &later).expect("cube");

    let mut ui = Harness::new(&catalog, &source);
    ui.editor.set_data_root(Some(&root));
    crate::lut::install_panel(&ui.app, &ui.editor);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let state = app.global::<LutState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |command: &str, params: serde_json::Value| {
        commands.execute(command, &params).expect(command);
    };
    let lut = |ui: &Harness| ui.editor.edits.borrow().lut().clone();
    let shown = |ui: &mut Harness, id: &str| {
        ui.render();
        widgets::find(&ui.app, id).is_ok()
    };

    // One LUT section (#437), collapsed at first: the heading only.
    assert!(
        !shown(&mut ui, "develop.section.lut"),
        "no separate LUT section"
    );
    scroll_panel_to(&mut ui, "develop.section.luts");
    assert!(!shown(&mut ui, "develop.lut.name"));
    run("develop.section", serde_json::json!({ "section": "luts" }));
    scroll_panel_to(&mut ui, "develop.section.luts");
    // Without a LUT it is just the list.
    assert!(!shown(&mut ui, "develop.lut.name"), "no LUT to name");
    assert!(!shown(&mut ui, "develop.lut.clear"), "nothing to clear");
    assert!(
        !shown(&mut ui, "develop.lut.input"),
        "no input without a LUT"
    );
    assert!(
        !shown(&mut ui, "slider.lut.strength"),
        "no strength without a LUT"
    );

    // An import is one step that applies the LUT, copied into the app's
    // LUTs folder under its name.
    run(
        "develop.lut.import",
        serde_json::json!({ "path": swap_path.to_str().expect("utf-8") }),
    );
    ui.render();
    let applied = lut(&ui);
    let id = applied.id.clone().expect("applied");
    assert_eq!(applied.name, "Swap Look");
    assert_eq!(applied.strength, 100.0);
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.app.get_undo_label(), "Undo LUT: Swap Look");
    assert!(root.join("LUTs/Swap Look.cube").is_file());
    assert!(
        !luts::library_dir_for(&catalog).exists(),
        "nothing per catalog"
    );
    assert_eq!(state.get_name(), "Swap Look");
    assert!(state.get_has_lut() && !state.get_missing());
    assert!(shown(&mut ui, "develop.lut.name"));
    assert!(shown(&mut ui, "develop.lut.input"));
    assert!(shown(&mut ui, "develop.lut.clear"));
    // Above the list.
    let name = widgets::find(&ui.app, "develop.lut.name").expect("name");
    let filter = widgets::find(&ui.app, "lut.filter").expect("filter");
    assert!(name.rect().1 < filter.rect().1, "the photo's LUT is on top");
    assert!(ui.editor.edits.borrow().summary().contains("LUT Swap Look"));
    // The original may go: the photo keeps its look.
    std::fs::remove_file(&swap_path).expect("remove the original");
    assert!(!lut(&ui).is_missing());

    // A strength drag is one step.
    let slider = scroll_panel_to(&mut ui, "slider.lut.strength");
    let from = slider.point(0.5, 0.5);
    let to = LogicalPosition::new(from.x - 60.0, from.y);
    for (delay, event) in widgets::drag(from, to, PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    ui.render();
    let weaker = lut(&ui).strength;
    assert!(weaker < 100.0, "strength {weaker}");
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(ui.app.get_undo_label(), "Undo Strength");

    // The input menu and the command set the input, one step each.
    run("develop.lut.set", serde_json::json!({ "input": "f_log2" }));
    ui.render();
    assert_eq!(lut(&ui).input, develop_settings::LutInput::FLog2);
    assert_eq!(state.get_input_index(), 2);
    assert_eq!(ui.steps(), (3, 3));
    assert_eq!(ui.app.get_undo_label(), "Undo LUT Input: F-Log2");

    // × clears it; undo brings it back as it was.
    click_widget(&mut ui, "develop.lut.clear");
    ui.render();
    assert!(lut(&ui).is_default());
    assert!(!state.get_has_lut());
    assert!(!shown(&mut ui, "slider.lut.strength"));
    assert_eq!(ui.steps(), (4, 4));
    ui.shortcut(&[Key::Control], 'z');
    ui.render();
    assert_eq!(lut(&ui).strength, weaker);
    assert_eq!(lut(&ui).input, develop_settings::LutInput::FLog2);
    assert_eq!(state.get_name(), "Swap Look");

    // Collapsed, the heading names the LUT.
    run(
        "develop.section",
        serde_json::json!({ "section": "luts", "expanded": false }),
    );
    assert!(!shown(&mut ui, "develop.lut.name"));
    assert!(shown(&mut ui, "develop.luts.summary"));
    run(
        "develop.section",
        serde_json::json!({ "section": "luts", "expanded": true }),
    );

    // The section's switch is the LUT's (#383): off keeps the LUT, one
    // step.
    let (step, _) = ui.steps();
    run(
        "develop.toggle_section",
        serde_json::json!({ "section": "lut" }),
    );
    ui.render();
    assert!(
        !ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .section_enabled(develop_settings::SectionSwitch::Lut)
    );
    assert_eq!(lut(&ui).strength, weaker, "switching off keeps the LUT");
    let switch = widgets::find(&ui.app, "develop.switch.lut").expect("switch");
    assert_eq!(switch.to_json()["checked"], false, "{}", switch.to_json());
    assert_eq!(ui.steps().0, step + 1);
    ui.shortcut(&[Key::Control], 'z');
    ui.render();
    assert_eq!(ui.steps().0, step);
    let switch = widgets::find(&ui.app, "develop.switch.lut").expect("switch");
    assert_eq!(switch.to_json()["checked"], true, "{}", switch.to_json());

    // Reset All clears it.
    let change = ui.editor.edits.borrow_mut().reset_all();
    ui.editor.apply(Ok(change));
    ui.render();
    assert!(lut(&ui).is_default());
    ui.shortcut(&[Key::Control], 'z');
    ui.render();
    assert_eq!(lut(&ui).id.as_deref(), Some(id.as_str()));

    // A LUT whose file is missing keeps its reference and warns...
    let missing = develop_settings::LutAdjustments::with_lut(
        &later_id,
        "ETERNA F-Log2",
        develop_settings::LutInput::FLog2,
    );
    let change = ui.editor.edits.borrow_mut().set_lut(missing.clone(), "LUT");
    ui.editor.apply(Ok(change));
    ui.render();
    assert_eq!(lut(&ui), missing);
    assert!(state.get_missing());
    assert!(shown(&mut ui, "develop.lut.missing"));
    assert!(ui.editor.edits.borrow().summary().contains("(missing)"));
    // ...until the same file is imported again.
    run(
        "develop.lut.import",
        serde_json::json!({ "path": later_path.to_str().expect("utf-8") }),
    );
    ui.render();
    assert_eq!(lut(&ui).id.as_deref(), Some(later_id.as_str()));
    assert!(!state.get_missing());
    assert!(!shown(&mut ui, "develop.lut.missing"));
    assert_eq!(ui.editor.luts.borrow().entries().len(), 2);

    // Unknown LUTs and a strength without a LUT are clear errors.
    let error = commands
        .execute("develop.lut.set", &serde_json::json!({ "id": "Nope" }))
        .expect_err("unknown");
    assert!(error.to_string().contains("Swap Look"), "{error}");
    run("develop.lut.set", serde_json::json!({ "id": "none" }));
    commands
        .execute("develop.lut.set", &serde_json::json!({ "strength": 50 }))
        .expect_err("no LUT");
    let error = commands
        .execute(
            "develop.lut.import",
            &serde_json::json!({ "path": source.to_str().expect("utf-8") }),
        )
        .expect_err("not a LUT");
    assert!(error.to_string().contains("cannot be imported"), "{error}");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The LUTs panel (#368): a folder import keeps its folder; the filter
/// finds a LUT; resting on one previews it without a step and leaving ends
/// the preview; a click applies it as one step; renaming and moving keep
/// the photo's look (its stored name follows, in the catalog too);
/// duplicating copies; deleting asks first, naming the photos in this
/// catalog and the presets that use it and saying other catalogs were not
/// checked.
pub(super) fn luts_panel_previews_applies_renames_moves_and_deletes() {
    use develop_settings::luts;
    use image_domain::Lut3d;
    let workspace =
        std::env::temp_dir().join(format!("desktop-luts-panel-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let root = workspace.join("user");
    let film = workspace.join("Film");
    std::fs::create_dir_all(&film).expect("film");
    let provia = Lut3d::from_fn(2, |[r, g, b]| [g, b, r])
        .expect("lut")
        .to_cube();
    let provia_id = luts::id_of(provia.as_bytes());
    std::fs::write(film.join("Provia.cube"), &provia).expect("cube");
    let eterna = Lut3d::from_fn(2, |[r, g, b]| [b, r, g])
        .expect("lut")
        .to_cube();
    std::fs::write(film.join("Eterna F-Log2.cube"), &eterna).expect("cube");

    let mut ui = Harness::new(&catalog, &source);
    ui.editor.set_data_root(Some(&root));
    crate::lut::install_panel(&ui.app, &ui.editor);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let run = |command: &str, params: serde_json::Value| {
        commands.execute(command, &params).expect(command);
    };
    let panel = |ui: &Harness| crate::lut::inspect_panel(&ui.app, &ui.editor);
    let lut = |ui: &Harness| ui.editor.edits.borrow().lut().clone();
    let committed = |ui: &Harness| ui.editor.edits.borrow().committed_lut().clone();

    assert_eq!(
        panel(&ui)["empty"],
        "No LUTs yet: ⋯ imports a .cube file or a folder of them"
    );
    run(
        "develop.luts.import",
        serde_json::json!({ "path": film.to_str().expect("utf-8") }),
    );
    assert!(root.join("LUTs/Film/Provia.cube").is_file());
    let rows = panel(&ui)["rows"].clone();
    assert_eq!(rows[0]["kind"], "group");
    assert_eq!(rows[0]["name"], "Film");
    assert_eq!(rows[1]["name"], "Eterna F-Log2");
    assert_eq!(rows[1]["input"], "F-Log2");
    assert_eq!(rows[2]["name"], "Provia");
    // Importing again copies nothing.
    run(
        "develop.luts.import",
        serde_json::json!({ "path": film.to_str().expect("utf-8") }),
    );
    assert_eq!(ui.editor.luts.borrow().entries().len(), 2);
    assert!(ui.editor.message().contains("2 already there"));
    assert!(
        !ui.app.get_status_label().contains("already"),
        "not over the photo"
    );

    // The filter finds and highlights a LUT, which previews.
    run("develop.luts.filter", serde_json::json!({ "text": "prov" }));
    let shown = panel(&ui);
    assert_eq!(shown["rows"].as_array().expect("rows").len(), 2);
    assert_eq!(shown["highlighted"]["name"], "Provia");
    run("develop.luts.filter", serde_json::json!({ "text": "" }));

    // Resting on a LUT previews it without a step; leaving ends it.
    let app = ui.app.clone_strong();
    let state = app.global::<LutPanelState>();
    state.invoke_hovered(2);
    assert_eq!(lut(&ui).id.as_deref(), Some(provia_id.as_str()));
    assert!(committed(&ui).is_default());
    assert_eq!(ui.steps(), (0, 0));
    assert_eq!(panel(&ui)["previewing"]["name"], "Provia");
    state.invoke_hovered(-1);
    assert!(lut(&ui).is_default());
    assert_eq!(panel(&ui)["previewing"], serde_json::Value::Null);

    // A click applies it as one step and marks the row.
    state.invoke_activate(2);
    ui.render();
    assert_eq!(committed(&ui).id.as_deref(), Some(provia_id.as_str()));
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.app.get_undo_label(), "Undo LUT: Provia");
    assert_eq!(panel(&ui)["rows"][2]["chosen"], true);

    // Renaming keeps the look; the photo's name follows, in the catalog
    // as well as in the open photo.
    run(
        "develop.luts.rename",
        serde_json::json!({ "name": "Provia", "to": "Provia 100F" }),
    );
    assert!(root.join("LUTs/Film/Provia 100F.cube").is_file());
    let renamed = committed(&ui);
    assert_eq!(renamed.id.as_deref(), Some(provia_id.as_str()));
    assert_eq!(renamed.name, "Provia 100F");
    assert!(!renamed.is_missing());
    assert_eq!(ui.app.global::<LutState>().get_name(), "Provia 100F");

    // Move to Folder: the dialog, a new folder, the look kept.
    run(
        "develop.luts.move",
        serde_json::json!({ "name": "Provia 100F" }),
    );
    assert_eq!(panel(&ui)["dialog"]["kind"], "move");
    state.set_new_group(true);
    state.set_dialog_group("Slide".into());
    state.invoke_dialog_confirm();
    assert_eq!(panel(&ui)["dialog"], serde_json::Value::Null);
    assert!(root.join("LUTs/Slide/Provia 100F.cube").is_file());
    assert!(!lut(&ui).is_missing());

    // Duplicate, then delete the copy: the original keeps the photo's look.
    run(
        "develop.luts.duplicate",
        serde_json::json!({ "name": "Provia 100F" }),
    );
    assert!(root.join("LUTs/Slide/Provia 100F 2.cube").is_file());
    run(
        "develop.luts.delete",
        serde_json::json!({ "name": "Provia 100F 2" }),
    );
    let note = panel(&ui)["dialog"]["note"]
        .as_str()
        .expect("note")
        .to_owned();
    assert!(note.contains("copy of this LUT"), "{note}");
    state.invoke_dialog_confirm();
    assert!(!root.join("LUTs/Slide/Provia 100F 2.cube").exists());
    assert!(!lut(&ui).is_missing());

    // Deleting the last copy asks first and says what was checked.
    run(
        "develop.luts.delete",
        serde_json::json!({ "name": "Provia 100F" }),
    );
    let note = panel(&ui)["dialog"]["note"]
        .as_str()
        .expect("note")
        .to_owned();
    assert!(
        note.contains("1 photo in this archive (“catalog”) uses it"),
        "{note}"
    );
    assert!(note.contains("No preset uses it"), "{note}");
    assert!(note.contains("Other archives were not checked"), "{note}");
    state.invoke_dialog_cancel();
    assert!(root.join("LUTs/Slide/Provia 100F.cube").is_file());
    run(
        "develop.luts.delete",
        serde_json::json!({ "name": "Provia 100F", "confirm": true }),
    );
    assert!(!root.join("LUTs/Slide/Provia 100F.cube").exists());
    assert!(lut(&ui).is_missing());
    run("develop.luts.reveal", serde_json::Value::Null);

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A click on the photo picks its white balance and ends picking, and the
/// Pick button follows (#113). Picking needs the opened photo, so this runs
/// the develop pool on a headless GPU adapter and passes without one.
pub(super) fn white_balance_pick_button_follows_a_pick_on_the_photo() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    const PICK: &str = "develop.white_balance.pick";
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    let workspace = std::env::temp_dir().join(format!(
        "desktop-wb-photo-pick-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let mut ui = Harness::start(&workspace.join("catalog.sqlite3"));
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.app.global::<LibraryState>().set_active(false);
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    let deadline = Instant::now() + Duration::from_secs(300);
    while !(ui.editor.develop.render_report().opened && ui.app.get_controls_enabled()) {
        assert!(Instant::now() < deadline, "the photo did not open");
        assert_eq!(*ui.editor.fatal_error.borrow(), None);
        ui.editor.develop.pump();
        slint::platform::update_timers_and_animations();
        std::thread::sleep(Duration::from_millis(2));
    }
    ui.render();
    let app = ui.app.clone_strong();
    let state = app.global::<WhiteBalanceState>();
    let undo = ui.steps().0;

    click_widget(&mut ui, PICK);
    assert!(state.get_picking());
    assert!(widget_checked(&ui, PICK), "clicking Pick checks it");
    click_widget(&mut ui, "develop.viewport");
    assert!(!state.get_picking(), "a click on the photo picks");
    assert!(!widget_checked(&ui, PICK), "the button follows the pick");
    assert_eq!(ui.steps().0, undo + 1, "the pick is one step");

    ui.key('w');
    assert!(widget_checked(&ui, PICK), "W checks it");
    click_widget(&mut ui, "develop.viewport");
    assert!(!state.get_picking());
    assert!(!widget_checked(&ui, PICK), "the button follows the pick");

    // The crop tool owns clicks on the photo, so opening it ends picking.
    click_widget(&mut ui, PICK);
    assert!(state.get_picking());
    ui.key('r');
    assert!(
        app.global::<CropState>().get_active(),
        "the crop tool is open"
    );
    assert!(!state.get_picking(), "the crop tool ends picking");
    ui.render();
    assert!(
        crate::control::widgets::find(&ui.app, PICK).is_err(),
        "the crop panel (#177) hides White Balance"
    );
    ui.press_key(Key::Escape);
    assert!(!app.global::<CropState>().get_active());
    ui.render();
    assert!(
        !widget_checked(&ui, PICK),
        "the button followed the crop tool"
    );

    ui.editor.develop.shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Option held while picking previews the white balance under the pointer
/// (#381): the photo and Temp and Tint follow the pointer, marked as a
/// preview, with nothing recorded; releasing Option, leaving the photo or
/// Esc shows the edit again, and a click keeps the value as one step. Runs
/// the develop pool on a headless GPU adapter and passes without one. With
/// `PHOTO_WORKFLOW_UI_SNAPSHOT` set it saves the window picking and
/// previewing, and prints how long each previewed pointer move takes.
pub(super) fn white_balance_preview_follows_the_pointer_while_option_is_held() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use crate::control::widgets;

    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    let workspace = std::env::temp_dir().join(format!(
        "desktop-wb-hover-preview-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let mut ui = Harness::start(&workspace.join("catalog.sqlite3"));
    let capture = std::env::var_os("LYSARKIV_UI_SNAPSHOT")
        .or_else(|| std::env::var_os("PHOTO_WORKFLOW_UI_SNAPSHOT"))
        .is_some();
    if capture {
        ui.set_scale(2.0);
    }
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.app.global::<LibraryState>().set_active(false);
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    let draw = Harness::render_without_photo;
    let settle = |ui: &mut Harness, stage: &str| {
        let deadline = Instant::now() + Duration::from_secs(300);
        while !(ui.editor.develop.render_report().settled && ui.app.get_controls_enabled()) {
            assert!(Instant::now() < deadline, "{stage}: did not settle");
            assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
            ui.editor.develop.pump();
            slint::platform::update_timers_and_animations();
            std::thread::sleep(Duration::from_millis(2));
        }
        draw(ui);
    };
    settle(&mut ui, "open");
    ui.app.invoke_focus_current();
    let app = ui.app.clone_strong();
    let state = app.global::<WhiteBalanceState>();
    let live = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .white_balance
    };
    let committed = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .white_balance
    };
    let marked = |ui: &Harness, id: &str| {
        widgets::find(&ui.app, id).expect("slider").to_json()["description"]
            .as_str()
            .is_some_and(|description| description.starts_with("Preview"))
    };
    let unchanged = |ui: &Harness, steps: (usize, usize), how: &str| {
        assert!(!state.get_previewing(), "{how}: no preview");
        assert_eq!(live(ui), committed(ui), "{how}: the edit shows again");
        assert_eq!(ui.steps(), steps, "{how}: nothing recorded");
        assert!(!marked(ui, "slider.white_balance.temperature"), "{how}");
    };
    let viewport = widgets::find(&ui.app, "develop.viewport").expect("viewport");
    // The ColorChecker's middle grey (in the screenshots), then two more.
    let points = [(0.49, 0.83), (0.5, 0.5), (0.7, 0.55)].map(|(x, y)| viewport.point(x, y));
    let move_to = |ui: &Harness, at: slint::LogicalPosition| {
        ui.dispatch(WindowEvent::PointerMoved { position: at });
    };
    let alt = |ui: &Harness, down: bool| {
        let text = Key::Alt.into();
        ui.dispatch(if down {
            WindowEvent::KeyPressed { text }
        } else {
            WindowEvent::KeyReleased { text }
        });
    };
    let photo = |ui: &mut Harness, stage: &str| {
        settle(ui, stage);
        let frame = ui.editor.develop.read_current_frame().expect("frame");
        let scale = ui.app.window().scale_factor();
        let (x, y, _, _) = viewport.rect();
        let origin = ((x * scale).round() as u32, (y * scale).round() as u32);
        ui.snapshot_with_photo(stage, origin, &frame);
    };
    let before = committed(&ui);
    let steps = ui.steps();

    // Option does nothing until the picker is armed.
    move_to(&ui, points[0]);
    alt(&ui, true);
    alt(&ui, false);
    draw(&mut ui);
    unchanged(&ui, steps, "Option without the picker");

    ui.key('w');
    assert!(state.get_picking(), "W arms the picker");
    move_to(&ui, points[0]);
    draw(&mut ui);
    unchanged(&ui, steps, "picking, Option up");
    if capture {
        photo(&mut ui, "wb-hover-1-picking");
    }

    // Held: the white balance under the pointer, marked, nothing recorded.
    alt(&ui, true);
    draw(&mut ui);
    assert!(state.get_previewing(), "Option previews");
    let first = live(&ui);
    assert_ne!(first, before, "the photo shows the spot's white balance");
    assert_eq!(first.mode, WhiteBalanceMode::Custom, "as a pick sets it");
    assert_eq!(committed(&ui), before, "the edit is kept");
    assert_eq!(ui.steps(), steps, "a preview records nothing");
    for id in [
        "slider.white_balance.temperature",
        "slider.white_balance.tint",
    ] {
        assert!(marked(&ui, id), "{id} is marked as a preview");
        let value = widgets::find(&ui.app, id).expect("slider").to_json()["value"]
            .as_f64()
            .expect("value");
        let shown = if id.ends_with("tint") {
            first.tint
        } else {
            first.temperature_k
        };
        assert!(
            (value - f64::from(shown)).abs() < 1.0,
            "{id} shows the previewed {shown}, not {value}"
        );
    }
    if capture {
        photo(&mut ui, "wb-hover-2-previewing");
    }

    // It follows the pointer, a fresh frame per move.
    let runs = |ui: &Harness| ui.editor.develop.render_report().stats.expect("stats").runs;
    let runs_before = runs(&ui);
    let mut seen = vec![first];
    let mut times = Vec::new();
    let (from, to) = (viewport.point(0.15, 0.3), viewport.point(0.85, 0.7));
    for step in 0..=40 {
        let f = step as f32 / 40.0;
        let at =
            slint::LogicalPosition::new(from.x + (to.x - from.x) * f, from.y + (to.y - from.y) * f);
        let started = Instant::now();
        move_to(&ui, at);
        let wanted = ui.editor.develop.render_report().current;
        let deadline = Instant::now() + Duration::from_secs(10);
        while ui.editor.develop.render_report().presented != wanted {
            assert!(Instant::now() < deadline, "move {step}: no frame");
            ui.editor.develop.pump();
            slint::platform::update_timers_and_animations();
        }
        times.push(started.elapsed());
        ui.wait(16);
        if live(&ui) != *seen.last().expect("seen") {
            seen.push(live(&ui));
        }
    }
    assert!(
        seen.len() >= 3,
        "the preview follows the pointer: {} white balances",
        seen.len()
    );
    assert_eq!(ui.steps(), steps, "moving records nothing");
    let runs_after = runs(&ui);
    times.sort_unstable();
    eprintln!(
        "white balance preview: {} moves, {} white balances, {} source reruns, frame shown after median {:.1} ms, p95 {:.1} ms, max {:.1} ms",
        times.len(),
        seen.len(),
        runs_after.source - runs_before.source,
        times[times.len() / 2].as_secs_f64() * 1000.0,
        times[times.len() * 95 / 100].as_secs_f64() * 1000.0,
        times[times.len() - 1].as_secs_f64() * 1000.0,
    );

    // Released: the edit again, no undo step.
    alt(&ui, false);
    draw(&mut ui);
    unchanged(&ui, steps, "Option released");
    assert!(state.get_picking(), "still picking");
    assert_eq!(committed(&ui), before);

    // Leaving the photo ends it; coming back with Option held resumes it.
    alt(&ui, true);
    move_to(&ui, points[1]);
    assert!(state.get_previewing());
    ui.dispatch(WindowEvent::PointerExited);
    draw(&mut ui);
    unchanged(&ui, steps, "the pointer left the photo");
    move_to(&ui, points[1]);
    draw(&mut ui);
    assert!(state.get_previewing(), "back over the photo");

    // Esc, with Option still held, ends picking and the preview.
    ui.press_key(Key::Escape);
    draw(&mut ui);
    assert!(!state.get_picking(), "Esc ends picking");
    unchanged(&ui, steps, "Esc");
    alt(&ui, false);

    // A click while previewing keeps the value shown, as one step.
    ui.key('w');
    assert!(state.get_picking());
    alt(&ui, true);
    move_to(&ui, points[2]);
    draw(&mut ui);
    let shown = live(&ui);
    assert!(state.get_previewing());
    ui.click(points[2].x, points[2].y);
    draw(&mut ui);
    assert!(!state.get_picking(), "the click picks");
    assert!(!state.get_previewing(), "and ends the preview");
    assert_eq!(committed(&ui), shown, "the click keeps the previewed value");
    assert_eq!(live(&ui), shown);
    assert_eq!(ui.steps().0, steps.0 + 1, "the pick is one step");
    assert_eq!(ui.app.get_undo_label(), "Undo White Balance Picker");
    alt(&ui, false);
    draw(&mut ui);
    assert_eq!(committed(&ui), shown, "releasing after a click keeps it");
    assert!(!marked(&ui, "slider.white_balance.temperature"));

    ui.editor.develop.shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The control channel (#30) names widgets by id from the accessibility
/// tree, at the rectangles the user sees, and its pointer gestures reach
/// them like real input.
pub(super) fn control_widgets_name_and_drag_the_exposure_slider() {
    use crate::control::widgets;

    let workspace =
        std::env::temp_dir().join(format!("desktop-widgets-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    // The zoom bar shows once a view is ready.
    ui.app.global::<DevelopInput>().set_ready(true);
    ui.render();

    let list = widgets::list(&ui.app);
    let ids: Vec<&str> = list.iter().map(|widget| widget.id.as_str()).collect();
    for id in [
        "slider.light.exposure",
        "slider.color.saturation",
        "button:Fit",
        "button:1:2",
        "button:100%",
        "develop.viewport",
    ] {
        assert!(ids.contains(&id), "{id} missing from {ids:?}");
    }
    let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
    assert_eq!(unique.len(), ids.len(), "ids repeat: {ids:?}");

    let slider = widgets::find(&ui.app, "slider.light.exposure").expect("slider");
    assert_eq!(slider.role.as_deref(), Some("slider"));
    assert!(widgets::matches(&slider, Some("slider"), Some("exposure")));
    let json = slider.to_json();
    assert_eq!(json["value"], 0.0, "{json}");
    assert_eq!(json["minimum"], -5.0, "{json}");
    // The rectangle is where the pixels are: the track found by colour
    // lies inside it.
    let (_, track_y) = ui.slider_row();
    let rect = &json["rect"];
    let (top, height) = (
        rect["y"].as_f64().expect("y") as f32,
        rect["height"].as_f64().expect("height") as f32,
    );
    assert!(
        top <= track_y && track_y <= top + height,
        "track at {track_y}, rect {rect}"
    );

    let from = slider.point(0.5, 0.5);
    let to = LogicalPosition::new(from.x + 40.0, from.y);
    for (delay, event) in widgets::drag(from, to, PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    ui.render();
    assert!(ui.exposure() > 0.5, "exposure {}", ui.exposure());

    // A perspective slider (#121): live while dragging, one step on
    // release, through the registry like the tone sliders.
    let slider = scroll_panel_to(&mut ui, "slider.geometry.perspective_vertical");
    let (steps, _) = ui.steps();
    let from = slider.point(0.5, 0.5);
    let to = LogicalPosition::new(from.x - 40.0, from.y);
    for (delay, event) in widgets::drag(from, to, PointerEventButton::Left) {
        ui.wait(delay.as_millis() as u64);
        ui.dispatch(event);
    }
    ui.render();
    let geometry = ui.editor.edits.borrow().geometry();
    assert!(
        geometry.perspective_vertical < -10.0,
        "vertical {}",
        geometry.perspective_vertical
    );
    assert_eq!(geometry.perspective_vertical.fract(), 0.0, "whole steps");
    assert_eq!(ui.steps().0, steps + 1, "drag = one step");
    assert_eq!(ui.app.get_undo_label(), "Undo Vertical");
    let _ = std::fs::remove_dir_all(&workspace);
}

pub(super) fn shift_drag_changes_exposure_speed_without_a_jump() {
    let workspace = tempfile::tempdir().expect("workspace");
    let source = workspace.path().join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let ui = Harness::new(&workspace.path().join("catalog.sqlite3"), &source);
    let (x, y) = ui.slider_row();
    let move_to = |offset| {
        ui.wait(16);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x + offset, y),
        });
        ui.live_exposure()
    };
    let shift = |held| {
        let text = Key::Shift.into();
        ui.dispatch(if held {
            WindowEvent::KeyPressed { text }
        } else {
            WindowEvent::KeyReleased { text }
        });
    };

    // Starting with Shift down works even before the slider has focus.
    shift(true);
    ui.press(x, y);
    let fine = move_to(20.0);
    assert!(fine > 0.0);
    shift(false);
    assert_eq!(ui.live_exposure(), fine, "releasing Shift must not jump");
    let normal = move_to(40.0);
    assert!(
        (normal - fine - 10.0 * fine).abs() < 0.06,
        "{fine} -> {normal}"
    );
    shift(true);
    assert_eq!(ui.live_exposure(), normal, "pressing Shift must not jump");
    let end = move_to(60.0);
    assert!((end - normal - fine).abs() < 0.015, "{normal} -> {end}");

    assert_eq!(ui.steps(), (0, 0));
    ui.release(x + 60.0, y);
    assert_eq!(ui.steps(), (1, 1), "the whole drag is one step");
    assert_eq!(ui.exposure(), end);
    ui.press_key(Key::RightArrow);
    shift(false);
    assert_eq!(ui.steps(), (2, 2));
    assert!(
        (ui.exposure() - end - 0.1).abs() < 0.001,
        "Shift does not scale arrow keys"
    );
    ui.editor.develop.shutdown();
}

legacy_checks!(develop_panel_checks;
    develop_panel_drag_reset_and_undo_redo_end_to_end,
    shift_drag_changes_exposure_speed_without_a_jump,
    white_balance_menu_eyedropper_key_and_escape,
    presence_detail_disclosure_shows_threshold_and_size_beneath_their_controls,
    mask_presence_rows_need_process_six,
    white_balance_pick_button_follows_keys_and_clicks,
    black_white_button_menu_and_filter_follow_the_photo,
    lut_section_imports_chooses_weakens_and_warns_when_missing,
    luts_panel_previews_applies_renames_moves_and_deletes,
    white_balance_pick_button_follows_a_pick_on_the_photo,
    white_balance_preview_follows_the_pointer_while_option_is_held,
    control_widgets_name_and_drag_the_exposure_slider,
);

/// The tips live in a pop-up on the panel title's ? (#412): it lists the
/// groups and closes with Esc or a click outside it. Below the last
/// section there is nothing but a warning, when there is one.
#[test]
fn develop_tips_open_from_the_title_and_close_with_escape_or_a_click_outside() {
    use i_slint_core::window::WindowInner;

    let dir = std::env::temp_dir().join(format!("pwl-develop-tips-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();
    let mut ui = Harness::new(&dir.join("catalog.sqlite3"), &source);
    let open = |ui: &Harness| WindowInner::from_pub(ui.app.window()).active_popups().len();

    let fine_print: Vec<String> = crate::control::widgets::list(&ui.app)
        .into_iter()
        .filter_map(|widget| widget.label)
        .filter(|label| label.contains("History") || label.contains("GPU viewport"))
        .collect();
    assert!(
        fine_print.is_empty(),
        "nothing below the last section: {fine_print:?}"
    );

    assert_eq!(open(&ui), 0);
    click_widget(&mut ui, "develop.tips");
    assert_eq!(open(&ui), 1, "? opens the tips");
    for group in ["Sliders", "Colour Mixer", "Panel", "Keys"] {
        assert!(popup_item(&ui, group).is_some(), "the tips have {group}");
    }
    ui.snapshot("tips");
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(open(&ui), 0, "Esc closes the tips");

    click_widget(&mut ui, "develop.tips");
    assert_eq!(open(&ui), 1);
    ui.click(20.0, 200.0);
    ui.render();
    assert_eq!(open(&ui), 0, "a click outside closes the tips");
    drop(ui);
    let _ = std::fs::remove_dir_all(&dir);
}
