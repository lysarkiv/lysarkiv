use super::*;

pub(super) fn crop_tool_keys_drag_presets_commit_and_cancel() {
    let workspace = std::env::temp_dir().join(format!("desktop-crop-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    let viewport = (
        ui.app.get_requested_texture_width() as u32,
        ui.app.get_requested_texture_height() as u32,
    );
    // The viewport's origin in the window, from where a zoom click lands.
    let host = Rc::new(ViewHost {
        app: ui.app.as_weak(),
        input: RefCell::new(ViewInput::new(1.0)),
        view: RefCell::new(Recorder {
            state: ViewState::new(IMAGE, viewport),
            anchor: None,
            motion: None,
        }),
    });
    install_input(&ui.app, Rc::clone(&host) as Rc<dyn InputHost>);
    ui.click(220.0, 300.0);
    let anchor = host.take_anchor();
    let origin = (220.0 - anchor.0 as f32, 300.0 - anchor.1 as f32);

    // A GFX 50R frame shot at the camera's 1:1 aspect.
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: Some(develop_pyramid::LevelRect::new(1032, 0, 7224, 6192)),
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let rect = |crop: &CropState<'_>| (crop.get_x0(), crop.get_y0(), crop.get_x1(), crop.get_y1());
    let committed_geometry = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .geometry
    };
    let live_geometry = |ui: &Harness| ui.editor.edits.borrow().geometry();

    // R opens the tool on the in-camera crop; Esc without changes records
    // nothing.
    ui.key('r');
    assert!(crop.get_active());
    let (x0, y0, x1, y1) = rect(&crop);
    assert!(((x1 - x0) - (y1 - y0)).abs() < 1.0, "{:?}", rect(&crop));
    assert_eq!(crop.get_preset(), "1:1");
    assert!(!crop.get_changed());
    ui.snapshot("crop-1-open-in-camera");
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    assert!(
        !ui.app.global::<LibraryState>().get_active(),
        "Esc stays in Develop"
    );
    assert_eq!(ui.steps(), (0, 0));

    // Dragging the top-left handle in, then Enter: one "Crop" step that
    // keeps the 1:1 ratio.
    ui.key('r');
    // The toolbar shrinks the viewport; the app republishes the overlay
    // after the resized frame, which a headless check never presents.
    ui.editor.publish_crop();
    let (x0, y0, _, _) = rect(&crop);
    let corner = (origin.0 + x0, origin.1 + y0);
    ui.press(corner.0, corner.1);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(corner.0 + 60.0, corner.1 + 60.0),
    });
    ui.release(corner.0 + 60.0, corner.1 + 60.0);
    ui.wait(1_000);
    assert!(crop.get_changed());
    let (x0, y0, x1, y1) = rect(&crop);
    assert!(((x1 - x0) - (y1 - y0)).abs() < 1.0);
    ui.snapshot("crop-2-dragged");
    ui.press_key(Key::Return);
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    let cropped = committed_geometry(&ui).crop.expect("a user crop");
    assert!(cropped.width < 0.75 && cropped.height < 1.0, "{cropped:?}");

    // Presets and X; the straighten slider previews; Esc drops it all.
    ui.key('R');
    crop.invoke_set_preset("3:2".into());
    assert_eq!(crop.get_preset(), "3:2");
    assert!(!crop.get_portrait());
    ui.key('x');
    assert!(crop.get_portrait());
    let (x0, y0, x1, y1) = rect(&crop);
    assert!(y1 - y0 > x1 - x0);
    crop.invoke_straighten_changed(5.0);
    crop.invoke_straighten_released();
    assert_eq!(live_geometry(&ui).straighten_degrees, 5.0);
    assert_eq!(crop.get_straighten(), 5.0);
    ui.snapshot("crop-3-portrait-straightened");
    ui.press_key(Key::Escape);
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(live_geometry(&ui), committed_geometry(&ui));

    // Reset in the tool is an explicit full frame, level.
    ui.key('r');
    crop.invoke_reset();
    assert_eq!(crop.get_preset(), "Original");
    ui.key('r');
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(
        committed_geometry(&ui).crop,
        Some(image_domain::CropRect::FULL)
    );

    // Quarter turns and flip outside the tool are one step each.
    crop.invoke_rotate(true);
    assert_eq!(ui.steps(), (3, 3));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Rotate Right"));
    crop.invoke_flip();
    assert_eq!(
        ui.editor.edits.borrow().undo_label(),
        Some("Flip Horizontal")
    );
    assert_eq!(ui.steps(), (4, 4));

    // While the tool is open it takes every key (G does not leave
    // Develop); undo closes it first.
    ui.key('r');
    ui.key('g');
    assert!(crop.get_active());
    assert!(!ui.app.global::<LibraryState>().get_active());
    ui.app.invoke_undo();
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (3, 4));

    // Typed ratios (#93) apply like presets; saved ones are kept next to
    // the catalog and recognised when the tool opens on such a crop.
    let saved = |crop: &CropState<'_>| {
        crop.get_aspect_items()
            .iter()
            .filter(|item| item.removable)
            .map(|item| item.label.to_string())
            .collect::<Vec<_>>()
    };
    let presets_file = crate::crop::CropPresets::path_for(&catalog);
    ui.key('r');
    assert!(
        crop.get_aspect_items()
            .iter()
            .any(|item| item.label == "65:24" && !item.removable)
    );
    assert!(!crop.invoke_apply_custom("wide".into()));
    assert!(crop.invoke_apply_custom("2.39:1".into()));
    assert_eq!(crop.get_preset(), "2.39:1");
    let (x0, y0, x1, y1) = rect(&crop);
    let shown = (x1 - x0).max(y1 - y0) / (x1 - x0).min(y1 - y0);
    assert!((shown - 2.39).abs() < 0.02, "{shown}");
    assert!(crop.invoke_save_custom("2.39:1".into()));
    assert!(
        crop.invoke_save_custom("65:24".into()),
        "a built-in applies"
    );
    assert_eq!(crop.get_preset(), "65:24");
    assert_eq!(saved(&crop), ["2.39:1"], "but is not saved");
    assert_eq!(
        std::fs::read_to_string(&presets_file).expect("presets"),
        "2.39:1\n"
    );
    assert!(crop.invoke_apply_custom("239:100".into()));
    assert_eq!(crop.get_preset(), "2.39:1", "the saved label");
    ui.snapshot("crop-4-saved-ratio");
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (4, 4));
    ui.key('r');
    assert_eq!(crop.get_preset(), "2.39:1", "recognised on opening");
    crop.invoke_remove_preset("2.39:1".into());
    assert!(saved(&crop).is_empty());
    assert_eq!(std::fs::read_to_string(&presets_file).expect("presets"), "");

    // The same through the command registry (#32).
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: serde_json::Value| commands.execute(id, &params);
    run(
        "crop.set_aspect",
        serde_json::json!({ "width": 65, "height": 24 }),
    )
    .expect("a built-in ratio");
    assert_eq!(crop.get_preset(), "65:24");
    assert!(saved(&crop).is_empty(), "a built-in is never saved");
    run(
        "crop.set_aspect",
        serde_json::json!({ "width": 1.85, "height": 1, "save": true }),
    )
    .expect("set and save");
    assert_eq!(
        (crop.get_preset().to_string(), saved(&crop)),
        ("1.85:1".to_owned(), vec!["1.85:1".to_owned()])
    );
    assert!(
        run(
            "crop.set_aspect",
            serde_json::json!({ "width": 20, "height": 1 })
        )
        .is_err(),
        "too long to crop"
    );
    // A saved ratio is one of crop.preset's choices (#109) while saved.
    let preset_choices = || {
        let listed = commands.describe();
        let preset = listed
            .as_array()
            .and_then(|list| list.iter().find(|command| command["id"] == "crop.preset"))
            .expect("crop.preset")
            .clone();
        preset["params"][0]["values"].clone()
    };
    assert!(
        preset_choices()
            .as_array()
            .is_some_and(|values| values.last() == Some(&"1.85:1".into()))
    );
    run("crop.preset", serde_json::json!({ "preset": "3:2" })).expect("built in");
    assert_eq!(crop.get_preset(), "3:2");
    run("crop.preset", serde_json::json!({ "preset": "1.85:1" })).expect("saved");
    assert_eq!(crop.get_preset(), "1.85:1");
    run(
        "crop.remove_aspect",
        serde_json::json!({ "ratio": "1.85:1" }),
    )
    .expect("remove");
    assert!(saved(&crop).is_empty());
    assert!(matches!(
        run("crop.preset", serde_json::json!({ "preset": "1.85:1" })),
        Err(commands::CommandError::InvalidParams { .. })
    ));
    assert!(
        !preset_choices()
            .as_array()
            .is_some_and(|values| values.contains(&"1.85:1".into()))
    );
    assert!(matches!(
        run(
            "crop.remove_aspect",
            serde_json::json!({ "ratio": "1.85:1" })
        ),
        Err(commands::CommandError::Failed { .. })
    ));
    ui.press_key(Key::Escape);
    assert_eq!(ui.steps(), (4, 4));
    assert_eq!(
        run(
            "crop.set_aspect",
            serde_json::json!({ "width": 3, "height": 2 })
        ),
        Err(commands::CommandError::Disabled("crop.set_aspect".into())),
        "only while cropping"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

pub(super) fn crop_ruler_levels_or_plumbs_a_drawn_line_and_esc_leaves_it() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-ruler-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    let viewport = (
        ui.app.get_requested_texture_width() as u32,
        ui.app.get_requested_texture_height() as u32,
    );
    // The viewport's origin in the window, from where a zoom click lands.
    let host = Rc::new(ViewHost {
        app: ui.app.as_weak(),
        input: RefCell::new(ViewInput::new(1.0)),
        view: RefCell::new(Recorder {
            state: ViewState::new(IMAGE, viewport),
            anchor: None,
            motion: None,
        }),
    });
    install_input(&ui.app, Rc::clone(&host) as Rc<dyn InputHost>);
    ui.click(220.0, 300.0);
    let anchor = host.take_anchor();
    let origin = (220.0 - anchor.0 as f32, 300.0 - anchor.1 as f32);
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let ruler = app.global::<RulerState>();
    let committed_straighten = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .geometry
            .straighten_degrees
    };
    // A drag over the middle of the viewport by (dx, dy).
    let draw = |ui: &mut Harness, dx: f32, dy: f32, snapshot: Option<&str>| {
        let from = (origin.0 + 150.0, origin.1 + 200.0);
        ui.press(from.0, from.1);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(from.0 + dx / 2.0, from.1 + dy / 2.0),
        });
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(from.0 + dx, from.1 + dy),
        });
        if let Some(stage) = snapshot {
            ui.snapshot(stage);
        }
        ui.release(from.0 + dx, from.1 + dy);
        ui.wait(1_000);
    };
    let tilt = |degrees: f32| degrees.to_radians().tan();

    // L turns the ruler on in the crop tool only.
    ui.key('l');
    assert!(!ruler.get_active(), "only in the crop tool");
    ui.key('r');
    ui.editor.publish_crop();
    ui.key('l');
    assert!(ruler.get_active());
    ui.snapshot("ruler-1-on");

    // A line 4° down to the right: the photo turns 4° anticlockwise, and
    // the ruler goes off; the crop tool stays open.
    draw(&mut ui, 200.0, 200.0 * tilt(4.0), Some("ruler-2-drawing"));
    assert!(!ruler.get_active());
    assert!(!ruler.get_drawing());
    assert!(crop.get_active());
    assert!(
        (crop.get_straighten() + 4.0).abs() < 0.05,
        "{}",
        crop.get_straighten()
    );
    ui.snapshot("ruler-3-levelled");

    // A click draws no line and keeps the ruler; Esc leaves the ruler
    // only, then Enter commits one "Crop" step that undo takes back.
    ui.key('l');
    draw(&mut ui, 1.0, 1.0, None);
    assert!(ruler.get_active(), "a click is not a line");
    ui.press_key(Key::Escape);
    assert!(!ruler.get_active());
    assert!(crop.get_active(), "Esc leaves the ruler, not the tool");
    assert!((crop.get_straighten() + 4.0).abs() < 0.05);
    // Esc during a drag drops the line.
    ui.key('l');
    let from = (origin.0 + 150.0, origin.1 + 200.0);
    ui.press(from.0, from.1);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(from.0 + 120.0, from.1 + 30.0),
    });
    assert!(ruler.get_drawing());
    ui.press_key(Key::Escape);
    ui.release(from.0 + 120.0, from.1 + 30.0);
    assert!(!ruler.get_active() && crop.get_active());
    assert!((crop.get_straighten() + 4.0).abs() < 0.05);
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    assert!((committed_straighten(&ui) + 4.0).abs() < 0.05);
    ui.app.invoke_undo();
    assert_eq!(committed_straighten(&ui), 0.0);

    // After a quarter turn and a flip, a line leaning 3° right at the top
    // turns the photo plumb, through the command and its button.
    crop.invoke_rotate(true);
    crop.invoke_flip();
    ui.key('r');
    ui.editor.publish_crop();
    let commands = Rc::clone(&ui.editor.commands);
    commands
        .execute("crop.ruler", &serde_json::Value::Null)
        .expect("ruler on");
    assert!(ruler.get_active());
    draw(&mut ui, 150.0 * tilt(3.0), -150.0, None);
    assert!(
        (crop.get_straighten() + 3.0).abs() < 0.05,
        "{}",
        crop.get_straighten()
    );
    assert_eq!(
        commands.execute("crop.ruler_cancel", &serde_json::Value::Null),
        Err(commands::CommandError::Disabled("crop.ruler_cancel".into())),
        "only while the ruler is on"
    );
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    assert_eq!(
        commands.execute("crop.ruler", &serde_json::Value::Null),
        Err(commands::CommandError::Disabled("crop.ruler".into())),
        "only while cropping"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

pub(super) fn crop_guides_solve_perspective_live_and_commit_one_step() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-guides-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    let viewport = (
        ui.app.get_requested_texture_width() as u32,
        ui.app.get_requested_texture_height() as u32,
    );
    let host = Rc::new(ViewHost {
        app: ui.app.as_weak(),
        input: RefCell::new(ViewInput::new(1.0)),
        view: RefCell::new(Recorder {
            state: ViewState::new(IMAGE, viewport),
            anchor: None,
            motion: None,
        }),
    });
    install_input(&ui.app, Rc::clone(&host) as Rc<dyn InputHost>);
    ui.click(220.0, 300.0);
    let anchor = host.take_anchor();
    let origin = (220.0 - anchor.0 as f32, 300.0 - anchor.1 as f32);
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let guides = app.global::<GuidesState>();
    // Where the window shows the photo's point at fractions (u, v) of the
    // uncorrected frame, under the correction the tool has now.
    let at = |ui: &Harness, (u, v): (f64, f64)| {
        let editor = &ui.editor;
        let tool_point = editor.crop.borrow().as_ref().map(|session| {
            let tool = session.tool();
            let (w, h) = tool.oriented_size();
            tool.oriented_to_tool((u * f64::from(w), v * f64::from(h)))
                .expect("on the photo")
        });
        let view = editor.develop.view_state().expect("a view");
        let (x, y) = view.image_to_screen(tool_point.expect("cropping"));
        (origin.0 + x as f32, origin.1 + y as f32)
    };
    let drag = |ui: &mut Harness, from: (f32, f32), to: (f32, f32), snapshot: Option<&str>| {
        ui.press(from.0, from.1);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0),
        });
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(to.0, to.1),
        });
        if let Some(stage) = snapshot {
            ui.snapshot(stage);
        }
        ui.release(to.0, to.1);
        ui.wait(1_000);
    };
    let live = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .geometry
    };
    let committed = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .geometry
    };

    // G turns guided mode on in the crop tool only (in Develop it is the
    // grid).
    ui.key('g');
    assert!(!guides.get_active(), "only in the crop tool");
    ui.key('r');
    ui.editor.publish_crop();
    ui.key('g');
    assert!(guides.get_active());
    assert!(guides.get_status().contains("Guided"));
    ui.snapshot("guides-1-on");

    // Two edges leaning in towards the top, like a tall building shot
    // from below: one guide straightens, two set Vertical.
    let (a0, a1) = ((0.25, 0.9), (0.31, 0.1));
    let (b0, b1) = ((0.75, 0.9), (0.69, 0.1));
    let (from, to) = (at(&ui, a0), at(&ui, a1));
    drag(&mut ui, from, to, Some("guides-2-drawing"));
    assert_eq!(guides.get_verticals(), 1);
    assert_eq!(live(&ui).perspective_vertical, 0.0);
    assert!(live(&ui).straighten_degrees.abs() > 1.0);
    let (from, to) = (at(&ui, b0), at(&ui, b1));
    drag(&mut ui, from, to, None);
    assert_eq!(guides.get_verticals(), 2);
    let solved = live(&ui);
    assert!(solved.perspective_vertical < -10.0, "{solved:?}");
    assert!(solved.straighten_degrees.abs() < 0.05, "{solved:?}");
    assert!(guides.get_status().starts_with("Vertical -"));
    assert!(!guides.get_warning());
    assert!(crop.get_changed());
    assert_eq!(ui.steps(), (0, 0), "a preview until Done");
    ui.snapshot("guides-3-solved");

    // Dragging the first guide's top end further in re-solves while it
    // moves.
    let top = at(&ui, a1);
    let further = at(&ui, (0.34, 0.1));
    ui.press(top.0, top.1);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(further.0, further.1),
    });
    let stronger = live(&ui).perspective_vertical;
    assert!(stronger < solved.perspective_vertical - 1.0, "{stronger}");
    ui.release(further.0, further.1);
    ui.wait(1_000);
    assert_eq!(guides.get_verticals(), 2);

    // Backspace deletes it (the one last moved): one guide straightens.
    assert!(guides.get_can_delete());
    ui.press_key(Key::Backspace);
    assert_eq!(guides.get_verticals(), 1);
    assert_eq!(live(&ui).perspective_vertical, 0.0);
    // Drawn again; Esc leaves guided mode and keeps the correction and,
    // for the session, the guides.
    let (from, to) = (at(&ui, a0), at(&ui, a1));
    drag(&mut ui, from, to, None);
    assert_eq!(guides.get_verticals(), 2);
    let solved = live(&ui);
    ui.press_key(Key::Escape);
    assert!(!guides.get_active());
    assert!(crop.get_active(), "Esc leaves guided mode, not the tool");
    assert_eq!(live(&ui), solved);
    ui.key('g');
    assert_eq!(guides.get_verticals(), 2, "still there");
    // The ruler and guided mode take turns.
    ui.key('l');
    assert!(!guides.get_active());
    assert!(app.global::<RulerState>().get_active());
    ui.press_key(Key::Escape);

    // Enter commits one "Crop" step that undo takes back.
    ui.press_key(Key::Return);
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    assert!((committed(&ui).perspective_vertical - solved.perspective_vertical).abs() < 1e-3);
    ui.app.invoke_undo();
    assert_eq!(committed(&ui).perspective_vertical, 0.0);

    // Undone, the guides went with the values (they are kept with the
    // edit, #136); the commands are only for the tool.
    ui.key('r');
    ui.editor.publish_crop();
    let commands = Rc::clone(&ui.editor.commands);
    commands
        .execute("crop.guided", &serde_json::Value::Null)
        .expect("guided on");
    assert!(guides.get_active());
    assert_eq!(guides.get_verticals(), 0);
    assert_eq!(
        commands.execute("crop.guide_delete", &serde_json::Value::Null),
        Err(commands::CommandError::Disabled("crop.guide_delete".into())),
        "only with a guide selected"
    );
    commands
        .execute("crop.guided_cancel", &serde_json::Value::Null)
        .expect("guided off");
    assert_eq!(
        commands.execute("crop.guided_cancel", &serde_json::Value::Null),
        Err(commands::CommandError::Disabled(
            "crop.guided_cancel".into()
        )),
        "only while guided mode is on"
    );
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    assert_eq!(
        commands.execute("crop.guided", &serde_json::Value::Null),
        Err(commands::CommandError::Disabled("crop.guided".into())),
        "only while cropping"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Guided perspective's guides are kept with the edit (#136): Done commits
/// them with the values as one "Crop" step; leaving and re-entering the
/// tool, switching photos or a fresh controller (a relaunch) shows them
/// again without solving; they turn and flip with the photo; undo and redo
/// cover adding and deleting one; a step that changes only guides leaves
/// the render alone; a slider keeps them; and a paste that changes their
/// values, Reset in the tool and Reset All drop them.
pub(super) fn crop_guides_are_kept_with_the_edit() {
    use develop_settings::{GuideAxis, PerspectiveGuides, Section, SettingsTransfer};
    let (mut ui, workspace, origin) = crop_view_harness("guides-kept-check");
    let catalog = workspace.join("catalog.sqlite3");
    let source = workspace.join("photo.raf");
    let other = workspace.join("other.raf");
    std::fs::write(&other, b"raw").expect("other photo");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let guides = app.global::<GuidesState>();
    let commands = Rc::clone(&ui.editor.commands);
    // Where the window shows the as-shot point at fractions (u, v), under
    // the tool's turns and correction now.
    let at = |ui: &Harness, (u, v): (f64, f64)| {
        let editor = &ui.editor;
        let point = editor.crop.borrow().as_ref().map(|session| {
            let tool = session.tool();
            tool.oriented_to_tool(tool.as_shot_to_oriented((u, v)))
                .expect("on the photo")
        });
        let view = editor.develop.view_state().expect("a view");
        let (x, y) = view.image_to_screen(point.expect("cropping"));
        (origin.0 + x as f32, origin.1 + y as f32)
    };
    let drag = |ui: &mut Harness, from: (f32, f32), to: (f32, f32)| {
        ui.press(from.0, from.1);
        for step in 1..=4 {
            let t = step as f32 / 4.0;
            ui.dispatch(WindowEvent::PointerMoved {
                position: LogicalPosition::new(
                    from.0 + (to.0 - from.0) * t,
                    from.1 + (to.1 - from.1) * t,
                ),
            });
        }
        ui.release(to.0, to.1);
        ui.wait(1_000);
    };
    let open_guided = |ui: &mut Harness| {
        ui.key('r');
        ui.render();
        ui.editor.publish_crop();
        ui.key('g');
        assert!(guides.get_active());
    };
    let kept = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .guides
            .clone()
    };
    let committed = |ui: &Harness| ui.editor.edits.borrow().document().committed().clone();
    let live = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .geometry
    };
    let close = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
    let (a0, a1) = ((0.25, 0.9), (0.31, 0.1));
    let (b0, b1) = ((0.75, 0.9), (0.69, 0.1));

    // Two converging verticals; Done commits values and guides as one step.
    open_guided(&mut ui);
    for (from, to) in [(a0, a1), (b0, b1)] {
        let (from, to) = (at(&ui, from), at(&ui, to));
        drag(&mut ui, from, to);
    }
    let solved = live(&ui);
    assert!(solved.perspective_vertical < -10.0, "{solved:?}");
    ui.press_key(Key::Return);
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    let stored = kept(&ui);
    assert_eq!(stored.guides().len(), 2);
    assert!(
        stored
            .guides()
            .iter()
            .all(|guide| guide.axis == GuideAxis::Vertical)
    );
    assert!(close(stored.guides()[0].start, a0) && close(stored.guides()[1].end, b1));
    assert!(stored.base().is_zero());
    let solved = committed(&ui).adjustments.geometry;

    // Leaving and re-entering the tool shows them as they were, unsolved.
    open_guided(&mut ui);
    assert_eq!(guides.get_verticals(), 2);
    assert!(
        guides.get_status().contains("kept"),
        "{}",
        guides.get_status()
    );
    assert_eq!(live(&ui), solved);
    assert!(!crop.get_changed());
    ui.snapshot("guides-kept-1-restored");
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (1, 1), "nothing changed, nothing recorded");

    // Another photo has none; back, they come from the catalog, as they
    // do for a fresh controller (a relaunch).
    ui.open(&other);
    assert!(kept(&ui).is_empty());
    ui.open(&source);
    assert_eq!(kept(&ui), stored);
    let relaunched = crate::edits::EditController::open(&catalog, &source);
    assert_eq!(relaunched.guides(), &stored);
    open_guided(&mut ui);
    assert_eq!(guides.get_verticals(), 2);

    // A quarter turn in the tool keeps them on the photo, shown level now,
    // as shot unchanged; grabbing one solves the turned correction.
    commands
        .execute("crop.rotate", &serde_json::json!({ "clockwise": true }))
        .expect("turn");
    assert_eq!((guides.get_verticals(), guides.get_horizontals()), (0, 2));
    assert!(guides.get_status().contains("kept"));
    let end = at(&ui, a1);
    drag(&mut ui, end, end);
    let turned = live(&ui);
    assert!(
        (turned.perspective_horizontal.abs() - solved.perspective_vertical.abs()).abs() < 0.1
            && turned.perspective_vertical.abs() < 0.1,
        "{turned:?} vs {solved:?}"
    );
    ui.snapshot("guides-kept-2-turned");
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(kept(&ui).guides().len(), 2);
    assert!(
        kept(&ui)
            .guides()
            .iter()
            .all(|guide| guide.axis == GuideAxis::Vertical)
    );
    // Outside the tool a flip and a turn keep them exactly.
    let turned_kept = kept(&ui);
    ui.editor.flip();
    ui.editor.rotate(false);
    assert_eq!(kept(&ui), turned_kept);
    assert_eq!(ui.steps(), (4, 4));
    for _ in 0..3 {
        ui.app.invoke_undo();
    }
    assert_eq!(kept(&ui), stored);
    assert_eq!(committed(&ui).adjustments.geometry, solved);

    // Deleting a guide is part of the Crop step; undo and redo move it.
    open_guided(&mut ui);
    let start = at(&ui, b0);
    drag(&mut ui, start, start);
    ui.press_key(Key::Backspace);
    assert_eq!(guides.get_verticals(), 1);
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (2, 2), "the redo of the turn is gone");
    assert_eq!(kept(&ui).guides().len(), 1);
    assert_eq!(live(&ui).perspective_vertical, 0.0, "one guide straightens");
    ui.app.invoke_undo();
    assert_eq!(kept(&ui), stored);
    assert_eq!(committed(&ui).adjustments.geometry, solved);
    ui.app.invoke_redo();
    assert_eq!(kept(&ui).guides().len(), 1);
    ui.app.invoke_undo();

    // A slider keeps them; the tool shows them again, off their axes.
    {
        let mut edits = ui.editor.edits.borrow_mut();
        edits
            .preview(ControlId::PERSPECTIVE_VERTICAL.as_str(), -3.0)
            .expect("slider");
        edits
            .release(ControlId::PERSPECTIVE_VERTICAL.as_str())
            .expect("release");
    }
    assert_eq!(
        committed(&ui).adjustments.geometry.perspective_vertical,
        -3.0
    );
    assert_eq!(kept(&ui), stored);
    open_guided(&mut ui);
    assert_eq!(guides.get_verticals(), 2);
    ui.press_key(Key::Escape);
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());

    // A paste of the same framing keeps them; of other values drops them
    // in the same step, which undo takes back.
    let paste = |ui: &Harness, adjustments| {
        let transfer = SettingsTransfer::new(adjustments, Section::ALL);
        let change = ui
            .editor
            .edits
            .borrow_mut()
            .paste(&transfer, "Paste Settings");
        ui.editor.apply(Ok(change));
    };
    let mut same = committed(&ui).adjustments;
    same.light.exposure_ev = 1.0;
    paste(&ui, same);
    assert_eq!(kept(&ui), stored);
    let steps = ui.steps();
    let mut other_values = committed(&ui).adjustments;
    other_values.geometry.perspective_vertical = -20.0;
    paste(&ui, other_values);
    assert_eq!(ui.steps().0, steps.0 + 1);
    assert!(kept(&ui).is_empty(), "pasted values drop the guides");
    ui.app.invoke_undo();
    assert_eq!(kept(&ui), stored);

    // The tool's Reset drops them, as does Reset All.
    open_guided(&mut ui);
    crop.invoke_reset();
    assert_eq!(guides.get_verticals(), 0);
    ui.press_key(Key::Return);
    assert!(kept(&ui).is_empty());
    ui.app.invoke_undo();
    assert_eq!(kept(&ui), stored);
    let change = ui.editor.edits.borrow_mut().reset_all();
    ui.editor.apply(Ok(change));
    assert_eq!(committed(&ui), DevelopSettings::default());

    // A guide that solves nothing (plumb already) is a step of guides
    // alone: recorded and undone, but nothing to render.
    let before = committed(&ui);
    let (parameters, key) = (before.to_edit_parameters().unwrap(), before.render_key());
    open_guided(&mut ui);
    let (from, to) = (at(&ui, (0.5, 0.8)), at(&ui, (0.5, 0.2)));
    drag(&mut ui, from, to);
    assert_eq!(
        live(&ui),
        before.adjustments.geometry,
        "{}",
        guides.get_status()
    );
    ui.press_key(Key::Return);
    let after = committed(&ui);
    assert_eq!(after.guides.guides().len(), 1);
    assert_eq!(after.adjustments, before.adjustments);
    assert_eq!(after.to_edit_parameters().unwrap(), parameters);
    assert_eq!(after.render_key(), key);
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    ui.app.invoke_undo();
    assert_eq!(kept(&ui), PerspectiveGuides::default());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The live framing as Develop shows it, checked to show only image: the
/// constrained crop (#121) holds on the combined warp.
fn assert_framing_valid(ui: &Harness, how: &str) -> serde_json::Value {
    let framing = ui.editor.develop.framing().expect("framing");
    let report = crate::control::inspect::framing(&framing);
    assert_eq!(report["outline_outside"], 0, "{how}: {report}");
    report
}

/// The crop tool's side panel (#177): Crop & Straighten replaces the
/// Develop panel while the tool is open (Crop, then Transform and Lens,
/// the footer pinned), nothing is added under the photo, every control
/// fits on a 13" screen, the aspect list, the typed ratio, the lock and
/// the overlay work, and Esc or Done brings the Develop panel back as it
/// was.
pub(super) fn crop_panel_replaces_the_develop_panel_and_fits_a_13_inch_screen() {
    use crate::control::widgets;
    let (mut ui, workspace, _library) = lens_crop_harness("crop-panel-check");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let commands = Rc::clone(&ui.editor.commands);
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    let click = |ui: &mut Harness, id: &str| {
        let at = widgets::find(&ui.app, id).expect(id).point(0.5, 0.5);
        ui.click(at.x, at.y);
        ui.render();
    };
    const PANEL: [&str; 21] = [
        "crop.reset",
        "crop.reset_geometry",
        "crop.aspect",
        "crop.orientation",
        "crop.lock",
        "slider.crop.straighten",
        "crop.ruler",
        "crop.guided",
        "crop.rotate.left",
        "crop.rotate.right",
        "crop.flip",
        "crop.overlay",
        "crop.section.transform",
        "slider.geometry.perspective_vertical",
        "slider.geometry.perspective_horizontal",
        "crop.transform.guided",
        "crop.section.lens",
        "develop.lens.profile",
        "slider.geometry.distortion",
        "crop.cancel",
        "crop.done",
    ];

    // Develop, scrolled down to Lens, opened (it starts collapsed; #204).
    ui.render();
    // Presence's Detail rows (#172) open, to see them hidden too.
    for section in ["presence_detail", "lens"] {
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": section, "expanded": true }),
            )
            .expect("develop.section");
    }
    ui.render();
    scroll_panel_to(&mut ui, "slider.detail.texture_threshold");
    let viewport = rect(&ui, "develop.viewport");
    scroll_panel_to(&mut ui, "slider.geometry.distortion");
    let scrolled = rect(&ui, "slider.geometry.distortion");
    assert!(!shown(&ui, "crop.done"));

    // R: the panel is Crop & Straighten, the photo's area unchanged.
    ui.key('r');
    ui.render();
    assert!(crop.get_active());
    for id in PANEL {
        assert!(shown(&ui, id), "{id} shows while cropping");
    }
    for id in [
        "slider.light.exposure",
        "develop.section.light",
        "develop.section.histogram",
        "develop.section.presets",
        "develop.white_balance.mode",
        "develop.undo",
        "develop.section.presence_detail",
        "slider.detail.texture_threshold",
        "slider.detail.clarity_size",
    ] {
        assert!(!shown(&ui, id), "{id} is hidden while cropping");
    }
    assert_eq!(
        rect(&ui, "develop.viewport"),
        viewport,
        "nothing sits under the photo"
    );
    ui.snapshot("crop-panel-1-open");

    // On a 13" MacBook (1440x900 less the title bar) every control shows
    // above the pinned footer, which ends inside the window, with Larger
    // Text (#264) too.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    // (The software renderer's buffer stays the harness's size, so this
    // reads the layout without drawing it.)
    for larger in [false, true] {
        appearance::apply_text_size(&ui.app, larger);
        let (_, footer_top, ..) = rect(&ui, "crop.cancel");
        for id in &PANEL[..PANEL.len() - 2] {
            let (_, top, _, height) = rect(&ui, id);
            assert!(
                top + height <= footer_top,
                "{id} ends at {} below the footer at {footer_top} (larger: {larger})",
                top + height
            );
        }
        let (_, top, _, height) = rect(&ui, "crop.done");
        assert!(top + height <= 891.0, "Done ends at {}", top + height);
    }
    appearance::apply_text_size(&ui.app, false);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();

    // Tab hides the panel and shows it again; the tool stays open.
    ui.press_key(Key::Tab);
    ui.render();
    assert!(crop.get_active());
    assert!(!shown(&ui, "crop.done"));
    ui.press_key(Key::Tab);
    ui.render();
    assert!(shown(&ui, "crop.done"));

    // The aspect list: a choice applies; Custom… opens the ratio field,
    // which takes the typing.
    click(&mut ui, "crop.aspect");
    assert!(shown(&ui, "crop.aspect.as_shot"));
    click(&mut ui, "crop.aspect.4:5");
    assert_eq!(crop.get_preset(), "4:5");
    assert!(!shown(&ui, "crop.aspect.as_shot"), "the list closes");
    click(&mut ui, "crop.aspect");
    click(&mut ui, "crop.aspect.custom");
    assert!(crop.get_custom_open());
    ui.render();
    for letter in "3:1".chars() {
        ui.key(letter);
    }
    ui.press_key(Key::Return);
    ui.render();
    assert_eq!(crop.get_preset(), "3:1");
    assert!(crop.get_active(), "Enter in the field applies, not Done");

    // The lock: unlocked is Free; locked again holds the crop's ratio.
    commands
        .execute("crop.lock", &serde_json::json!({ "locked": false }))
        .expect("unlock");
    assert!(!crop.get_locked());
    assert_eq!(crop.get_preset(), "Free");
    commands
        .execute("crop.lock", &serde_json::json!({}))
        .expect("toggle");
    assert!(crop.get_locked());
    assert_eq!(crop.get_preset(), "3:1");

    // O cycles the overlay; `crop.overlay` chooses one.
    assert_eq!(crop.get_overlay(), "thirds");
    ui.key('o');
    assert_eq!(crop.get_overlay(), "grid");
    commands
        .execute(
            "crop.overlay",
            &serde_json::json!({ "overlay": "diagonals" }),
        )
        .expect("overlay");
    assert_eq!(crop.get_overlay(), "diagonals");
    ui.snapshot("crop-panel-2-custom-diagonals");

    // Esc: the Develop panel is back as it was, scrolled to Lens; the
    // ratio field is closed for next time. The overlay is kept.
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!crop.get_active());
    assert!(!crop.get_custom_open());
    assert_eq!(rect(&ui, "slider.geometry.distortion"), scrolled);
    assert!(!shown(&ui, "crop.done"));
    assert_eq!(ui.steps(), (0, 0));

    // Done commits the session as one step and brings it back too.
    ui.key('r');
    commands
        .execute("crop.preset", &serde_json::json!({ "preset": "1:1" }))
        .expect("square");
    click(&mut ui, "crop.done");
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(crop.get_overlay(), "diagonals");
    assert_eq!(rect(&ui, "slider.geometry.distortion"), scrolled);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The crop panel's icon buttons (#186) explain themselves: after a
/// moment's hover each shows a themed hint above it, naming what it does
/// and the key that does the same, inside the panel; a press hides it and
/// it goes when the pointer leaves. Flip's icon fills one of its mirrored
/// triangles.
pub(super) fn crop_icon_buttons_hint_their_action_and_key_after_a_moment() {
    use crate::control::widgets;
    let (mut ui, workspace, _library) = lens_crop_harness("crop-hint-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let hint = |ui: &mut Harness| {
        ui.render();
        widgets::find(&ui.app, "ui.hint").ok().map(|hint| {
            let json = hint.to_json();
            let key = json["description"].as_str().unwrap_or_default().to_owned();
            let rect = hint.rect();
            (hint.label.unwrap_or_default(), key, rect)
        })
    };
    let hover = |ui: &mut Harness, x: f32, y: f32| {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
        ui.render();
    };

    ui.render();
    ui.key('r');
    ui.render();
    assert!(crop.get_active());
    let (viewport_x, _, viewport_width, _) = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    let panel_left = viewport_x + viewport_width;
    for (id, label, key) in [
        ("crop.rotate.left", "Rotate Left", ","),
        ("crop.rotate.right", "Rotate Right", "."),
        ("crop.flip", "Flip Horizontal: mirror left to right", ""),
        ("crop.orientation", "Landscape: swap to portrait", "X"),
        ("crop.lock", "Aspect locked: handles keep the ratio", ""),
    ] {
        let button = widgets::find(&ui.app, id).expect(id);
        let (x, y, width, height) = button.rect();
        hover(&mut ui, x + width / 2.0, y + height / 2.0);
        assert_eq!(hint(&mut ui), None, "{id}: not at once");
        ui.wait(500);
        let (shown, shown_key, (hint_x, hint_y, hint_width, hint_height)) =
            hint(&mut ui).unwrap_or_else(|| panic!("{id} hints"));
        assert_eq!((shown.as_str(), shown_key.as_str()), (label, key), "{id}");
        assert!(hint_y + hint_height <= y, "{id}: the hint sits above it");
        assert!(
            hint_x >= panel_left && hint_x + hint_width <= WIDTH as f32,
            "{id}: the hint is inside the panel, {hint_x}..{}",
            hint_x + hint_width
        );
        if id == "crop.flip" {
            ui.snapshot("crop-hint-flip-graphite");
            crate::appearance::apply(&ui.app, crate::appearance::Theme::Warm);
            ui.snapshot("crop-hint-flip-warm");
            crate::appearance::apply(&ui.app, crate::appearance::Theme::Graphite);
        }
        // Off the button it goes.
        hover(&mut ui, viewport_x + viewport_width / 2.0, y + 200.0);
        assert_eq!(hint(&mut ui), None, "{id}: gone when the pointer leaves");
    }

    // A press hides it (and flips the photo); it waits for the pointer to
    // come back.
    let flip = widgets::find(&ui.app, "crop.flip").expect("flip");
    let at = flip.point(0.5, 0.5);
    hover(&mut ui, at.x, at.y);
    ui.wait(500);
    assert!(hint(&mut ui).is_some());
    ui.click(at.x, at.y);
    ui.wait(1_000);
    assert_eq!(hint(&mut ui), None, "a press puts it off");
    assert!(crop.get_changed(), "the click flipped the photo");
    ui.press_key(Key::Escape);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Rotate near the corners (#186): the crop tool's Fit leaves a band
/// outside a whole-frame crop's handles on every side, so the zone just
/// outside each corner is on screen; there the system pointer is hidden
/// and the drawn rotate pointer follows it, and a drag turns the photo
/// about the crop's centre. The handles, edges and inside keep their
/// shapes.
pub(super) fn crop_corners_rotate_zone_is_on_screen_at_fit_and_turns_about_the_centre() {
    use crate::control::widgets;
    let (mut ui, workspace, origin) = crop_view_harness("crop-rotate-zone-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let scale = ui.app.window().scale_factor();
    let glyph = |ui: &mut Harness| {
        ui.render();
        widgets::find(&ui.app, "crop.rotate_cursor")
            .ok()
            .map(|glyph| glyph.rect())
    };
    let hover = |ui: &mut Harness, at: (f32, f32)| {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(at.0, at.1),
        });
        ui.render();
    };
    // The crop on screen, logical window pixels.
    let rect = |crop: &CropState| {
        (
            origin.0 + crop.get_x0() / scale,
            origin.1 + crop.get_y0() / scale,
            origin.0 + crop.get_x1() / scale,
            origin.1 + crop.get_y1() / scale,
        )
    };

    ui.key('r');
    ui.render();
    ui.editor.publish_crop();
    let view = crop_view(&ui);
    assert_eq!(view["fit"], true);
    let (_, _, viewport_width, viewport_height) = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    let (x0, y0, x1, y1) = rect(&crop);
    let margin = crate::crop::FIT_MARGIN as f32;
    // A whole-frame crop: the photo's edge, at least the margin in from
    // the viewport's on every side, and exactly it on the tighter axis.
    let gaps = [
        x0 - origin.0,
        y0 - origin.1,
        origin.0 + viewport_width - x1,
        origin.1 + viewport_height - y1,
    ];
    assert!(gaps.iter().all(|gap| *gap >= margin - 0.5), "{gaps:?}");
    assert!(
        gaps.iter().any(|gap| (gap - margin).abs() < 0.5),
        "{gaps:?}"
    );

    // Just outside each corner handle, the rotate zone: on screen, the
    // system pointer hidden and the rotate pointer drawn centred on it.
    let reach = margin - crate::crop::ROTATE_BAND as f32 / 2.0;
    for (corner, (cx, cy), (sx, sy)) in [
        (0, (x0, y0), (-1.0, -1.0)),
        (1, (x1, y0), (1.0, -1.0)),
        (2, (x1, y1), (1.0, 1.0)),
        (3, (x0, y1), (-1.0, 1.0)),
    ] {
        let at = (cx + sx * reach, cy + sy * reach);
        assert!(
            at.0 > origin.0
                && at.0 < origin.0 + viewport_width
                && at.1 > origin.1
                && at.1 < origin.1 + viewport_height,
            "corner {corner}'s rotate zone is on screen: {at:?}"
        );
        hover(&mut ui, at);
        assert_eq!(crop.get_cursor(), "rotate", "corner {corner}");
        let (gx, gy, gw, gh) = glyph(&mut ui).expect("the rotate pointer");
        assert!(
            (gx + gw / 2.0 - at.0).abs() < 1.0 && (gy + gh / 2.0 - at.1).abs() < 1.0,
            "centred on the pointer"
        );
        // The handle itself still resizes.
        hover(&mut ui, (cx, cy));
        assert_eq!(
            crop.get_cursor(),
            if corner % 2 == 0 { "nwse" } else { "nesw" }
        );
        assert_eq!(
            glyph(&mut ui),
            None,
            "corner {corner}: the handle's pointer"
        );
    }
    hover(&mut ui, ((x0 + x1) / 2.0, y0));
    assert_eq!(crop.get_cursor(), "ns", "an edge");
    hover(&mut ui, ((x0 + x1) / 2.0, (y0 + y1) / 2.0));
    assert_eq!(crop.get_cursor(), "move");
    assert_eq!(glyph(&mut ui), None);

    // Hovering the top-right corner's zone, in either theme.
    let start = (x1 + reach, y0 - reach);
    hover(&mut ui, start);
    ui.snapshot("crop-rotate-zone-graphite");
    crate::appearance::apply(&ui.app, crate::appearance::Theme::Warm);
    ui.snapshot("crop-rotate-zone-warm");
    crate::appearance::apply(&ui.app, crate::appearance::Theme::Graphite);

    // A drag from there 10° round the crop's centre straightens it by 10°,
    // about that centre. The rotate pointer stays with it while it is over
    // the photo's viewport; past its edge the system pointer is back and
    // the drag still turns the photo.
    let centre = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (dx, dy) = (start.0 - centre.0, start.1 - centre.1);
    let radius = dx.hypot(dy);
    let from = dy.atan2(dx);
    let inside = |at: (f32, f32)| {
        at.0 >= origin.0
            && at.0 < origin.0 + viewport_width
            && at.1 >= origin.1
            && at.1 < origin.1 + viewport_height
    };
    ui.press(start.0, start.1);
    let mut left_the_viewport = false;
    for step in 1..=10 {
        let angle = from + (step as f32).to_radians();
        let at = (
            centre.0 + radius * angle.cos(),
            centre.1 + radius * angle.sin(),
        );
        hover(&mut ui, at);
        assert_eq!(crop.get_cursor(), "rotate");
        assert_eq!(
            glyph(&mut ui).is_some(),
            inside(at),
            "step {step} at {at:?}"
        );
        left_the_viewport |= !inside(at);
        if step == 2 {
            assert!(inside(at));
            ui.snapshot("crop-rotate-zone-dragging");
        }
    }
    assert!(left_the_viewport, "the band is narrow: the drag leaves it");
    assert!(
        (crop.get_straighten().abs() - 10.0).abs() < 0.2,
        "{}",
        crop.get_straighten()
    );
    let (nx0, ny0, nx1, ny1) = rect(&crop);
    assert!(
        ((nx0 + nx1) / 2.0 - centre.0).abs() < 1.0 && ((ny0 + ny1) / 2.0 - centre.1).abs() < 1.0,
        "about the crop's centre"
    );
    assert!(nx1 - nx0 < x1 - x0, "the crop shrinks to stay on the photo");
    let end = from + 10_f32.to_radians();
    ui.release(centre.0 + radius * end.cos(), centre.1 + radius * end.sin());
    ui.wait(1_000);
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// In the crop tool (#170), Lens ▸ Profile corrections, Transform's
/// Vertical and Horizontal and Lens's Distortion apply live: the tool stays
/// open, its crop refits to the new warp and stays inside it, Esc takes
/// them back and Done commits them with the crop as one step. Every other
/// control still commits the crop and closes the tool.
pub(super) fn crop_tool_applies_lens_and_transform_live_and_esc_reverts() {
    const PROFILE: &str = "develop.lens.profile";
    let (mut ui, workspace, _library) = lens_crop_harness("crop-lens-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let lens = app.global::<LensState>();
    let commands = Rc::clone(&ui.editor.commands);
    let vertical = ControlId::PERSPECTIVE_VERTICAL.as_str();
    let horizontal = ControlId::PERSPECTIVE_HORIZONTAL.as_str();
    let distortion = ControlId::DISTORTION.as_str();
    let live = |ui: &Harness| ui.editor.edits.borrow().geometry();
    let committed = |ui: &Harness| ui.editor.edits.borrow().document().committed().clone();
    let tool = |ui: &Harness| {
        ui.editor
            .crop
            .borrow()
            .as_ref()
            .map(|session| session.tool().geometry())
    };
    // The tool is open, previews what it shows, and the crop fits.
    let cropping = |ui: &mut Harness, how: &str| {
        ui.render();
        assert!(crop.get_active(), "{how}: the tool stays open");
        assert_eq!(tool(ui), Some(live(ui)), "{how}: the preview is the tool's");
        assert_framing_valid(ui, how);
        assert_eq!(crop.get_preset(), "1:1", "{how}: the aspect stays");
        let shown = live(ui);
        assert_eq!(
            lens.get_checked(),
            shown.profile_corrections,
            "{how}: the checkbox"
        );
    };

    // A square crop, committed.
    ui.key('r');
    crop.invoke_set_preset("1:1".into());
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (1, 1));
    let base = committed(&ui);
    let base_output = assert_framing_valid(&ui, "the square crop");
    assert!(base.adjustments.geometry.crop.is_some());
    assert!(base.adjustments.geometry.profile_corrections);

    // In the tool: Vertical by its slider, the profile by its checkbox
    // and Distortion by `develop.set`.
    ui.key('r');
    ui.render();
    ui.editor.publish_crop();
    app.invoke_control_changed(vertical.into(), -20.0);
    app.invoke_control_changed(vertical.into(), -40.0);
    app.invoke_control_released(vertical.into());
    cropping(&mut ui, "Vertical");
    assert_eq!(live(&ui).perspective_vertical, -40.0);
    let keystoned = assert_framing_valid(&ui, "Vertical");
    assert_eq!(keystoned["warped"], true);
    let width = |report: &serde_json::Value| report["output"][0].as_u64().expect("a width");
    assert!(
        width(&keystoned) < width(&base_output),
        "the crop shrinks into the corrected frame: {keystoned} vs {base_output}"
    );
    scroll_panel_to(&mut ui, PROFILE);
    click_widget(&mut ui, PROFILE);
    cropping(&mut ui, "the profile checkbox");
    assert!(!live(&ui).profile_corrections);
    assert!(!widget_checked(&ui, PROFILE));
    assert_eq!(
        assert_framing_valid(&ui, "profile off")["lens_profile"],
        false
    );
    ui.snapshot("crop-lens-1-profile-off");
    commands
        .execute("develop.set", &serde_json::json!({ distortion: 30 }))
        .expect("distortion");
    cropping(&mut ui, "Distortion");
    assert_eq!(live(&ui).distortion, 30.0);
    // Resetting a slider resets it in the tool.
    app.invoke_control_reset(distortion.into());
    cropping(&mut ui, "a slider reset");
    assert_eq!(live(&ui).distortion, 0.0);
    assert_eq!(ui.steps(), (1, 1), "nothing is recorded while cropping");
    assert!(crop.get_changed());

    // Esc takes it all back.
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    assert_eq!(committed(&ui), base);
    assert_eq!(live(&ui), base.adjustments.geometry);
    assert_eq!(ui.steps(), (1, 1));
    // Develop's own panel is back, scrolled as it was.
    scroll_panel_to(&mut ui, PROFILE);
    assert!(widget_checked(&ui, PROFILE), "the checkbox is back on");

    // Done commits them, with the crop, as one step.
    ui.key('r');
    ui.render();
    app.invoke_control_changed(vertical.into(), -40.0);
    app.invoke_control_released(vertical.into());
    commands
        .execute(PROFILE, &serde_json::json!({ "enabled": false }))
        .expect("profile off");
    cropping(&mut ui, "the profile command");
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ horizontal: 15, distortion: -10 }),
        )
        .expect("two at once");
    cropping(&mut ui, "Horizontal and Distortion");
    ui.snapshot("crop-lens-2-transformed");
    ui.press_key(Key::Return);
    assert!(!crop.get_active());
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    let done = committed(&ui).adjustments.geometry;
    assert_eq!(
        (
            done.perspective_vertical,
            done.perspective_horizontal,
            done.distortion,
            done.profile_corrections
        ),
        (-40.0, 15.0, -10.0, false)
    );
    assert_framing_valid(&ui, "committed");
    assert!(!lens.get_checked());
    ui.app.invoke_undo();
    assert_eq!(committed(&ui), base, "one step");
    ui.app.invoke_redo();
    assert_eq!(committed(&ui).adjustments.geometry, done);

    // Anything else commits the crop and closes the tool: a tone slider,
    // the white balance menu and Black & White.
    let exposure = ControlId::EXPOSURE.as_str();
    type Close<'a> = (&'a str, &'a dyn Fn(&Harness));
    let closes: [Close; 3] = [
        ("Exposure", &|ui| {
            ui.app.invoke_control_changed(exposure.into(), 0.5);
            ui.app.invoke_control_released(exposure.into());
        }),
        ("the white balance menu", &|ui| {
            ui.app.global::<WhiteBalanceState>().invoke_mode_selected(2);
        }),
        ("Black & White", &|ui| {
            ui.editor
                .commands
                .execute(
                    "develop.black_white",
                    &serde_json::json!({ "enabled": true }),
                )
                .expect("black & white");
        }),
    ];
    for (value, (how, close)) in [-30.0, -31.0, -32.0].into_iter().zip(closes) {
        ui.key('r');
        ui.render();
        app.invoke_control_changed(vertical.into(), value);
        app.invoke_control_released(vertical.into());
        let steps = ui.steps().0;
        close(&ui);
        assert!(!crop.get_active(), "{how} closes the tool");
        assert_eq!(ui.steps().0, steps + 2, "{how}: the crop, then itself");
        assert_eq!(
            committed(&ui).adjustments.geometry.perspective_vertical,
            value,
            "{how}: the crop was committed"
        );
    }
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Reset Geometry (#169) returns the crop, aspect, angle, ruler line,
/// guides, Transform and Lens to as shot as one step, keeping the quarter
/// turn, flip, tone, black & white and spots; from the Photo menu, and
/// in the crop tool, where it stays open, Esc takes it back and Done
/// commits it.
pub(super) fn reset_geometry_resets_the_framing_only_as_one_step() {
    use develop_settings::{GuideAxis, GuideBase, PerspectiveGuide, PerspectiveGuides};
    use image_domain::{CropRect, Geometry, Spot, SpotMode};
    const BUTTON: &str = "crop.reset_geometry";
    let (mut ui, workspace, _library) = lens_crop_harness("reset-geometry-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let commands = Rc::clone(&ui.editor.commands);
    let committed = |ui: &Harness| ui.editor.edits.borrow().document().committed().clone();
    let live = |ui: &Harness| ui.editor.edits.borrow().geometry();
    let reset = Geometry {
        quarter_turns: 1,
        flip_horizontal: true,
        ..Geometry::default()
    };

    // Tone, black & white and a spot; then every geometry field off as
    // shot, with guides.
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ ControlId::EXPOSURE.as_str(): 1.0 }),
        )
        .expect("exposure");
    commands
        .execute(
            "develop.black_white",
            &serde_json::json!({ "enabled": true }),
        )
        .expect("black & white");
    let spot = Spot {
        mode: SpotMode::Heal,
        x: 0.3,
        y: 0.4,
        source_x: 0.35,
        source_y: 0.45,
        radius: 0.02,
        feather: 0.5,
        opacity: 1.0,
    };
    let guides = PerspectiveGuides::new(
        [
            PerspectiveGuide {
                axis: GuideAxis::Vertical,
                start: (0.25, 0.9),
                end: (0.31, 0.1),
            },
            PerspectiveGuide {
                axis: GuideAxis::Vertical,
                start: (0.75, 0.9),
                end: (0.69, 0.1),
            },
        ],
        GuideBase::default(),
    );
    {
        let mut edits = ui.editor.edits.borrow_mut();
        edits.preview_spots(&[spot]).expect("spot");
        edits.commit("Spot Removal");
        edits
            .preview_geometry(Geometry {
                crop: Some(CropRect::new(0.2, 0.2, 0.5, 0.5)),
                straighten_degrees: 3.0,
                quarter_turns: 1,
                flip_horizontal: true,
                perspective_vertical: -20.0,
                perspective_horizontal: 10.0,
                distortion: 15.0,
                profile_corrections: false,
            })
            .expect("geometry");
        edits.preview_guides(guides.clone());
        edits.commit("Crop");
    }
    ui.editor.apply(Ok(crate::edits::Change::Committed));
    let edited = committed(&ui);
    let steps = ui.steps();
    assert_eq!(steps, (4, 4));
    assert!(commands.is_enabled("develop.reset_geometry"));

    // Photo ▸ Reset Geometry: one step, the rest kept.
    let (at, _) = menu_item(&mut ui, "Photo", "Reset Geometry");
    ui.click(at.x, at.y);
    ui.render();
    let after = committed(&ui);
    assert_eq!(after.adjustments.geometry, reset);
    assert!(after.guides.is_empty());
    assert_eq!(
        develop_settings::Adjustments {
            geometry: edited.adjustments.geometry,
            ..after.adjustments.clone()
        },
        edited.adjustments,
        "tone, black & white and spots are kept"
    );
    assert_eq!(after.process_version, edited.process_version);
    assert_eq!(ui.steps(), (5, 5));
    assert_eq!(app.get_undo_label(), "Undo Reset Geometry");
    assert!(app.global::<LensState>().get_checked(), "the profile is on");
    assert_framing_valid(&ui, "reset");
    ui.app.invoke_undo();
    assert_eq!(committed(&ui), edited, "undo restores it all");
    ui.app.invoke_redo();
    assert_eq!(committed(&ui), after);
    commands
        .execute("develop.reset_geometry", &serde_json::Value::Null)
        .expect("again");
    assert_eq!(ui.steps(), (5, 5), "nothing left to reset");
    assert!(
        app.get_status_label().contains("already as shot"),
        "{}",
        app.get_status_label()
    );
    ui.app.invoke_undo();

    // In the crop tool, with the ruler out: the tool stays open, the
    // ruler and guides go, and Esc takes it back.
    ui.key('r');
    ui.render();
    ui.editor.publish_crop();
    ui.key('l');
    assert!(app.global::<RulerState>().get_active());
    let shown_guides = |ui: &Harness| ui.editor.guides.borrow().guides().len();
    assert_eq!(shown_guides(&ui), 2);
    let button = crate::control::widgets::find(&ui.app, BUTTON)
        .expect("the toolbar's Reset Geometry")
        .to_json();
    assert_eq!(
        (&button["role"], &button["label"]),
        (&"button".into(), &"Reset Geometry".into())
    );
    ui.snapshot("reset-geometry-1-crop-tool");
    click_widget(&mut ui, BUTTON);
    assert!(crop.get_active());
    assert!(!app.global::<RulerState>().get_active());
    assert_eq!(shown_guides(&ui), 0);
    assert_eq!(live(&ui), reset);
    assert_eq!(crop.get_preset(), "Original");
    assert_eq!(crop.get_straighten(), 0.0);
    assert!(crop.get_changed());
    assert_eq!(ui.steps(), (4, 5), "a preview");
    assert_framing_valid(&ui, "in the tool");
    ui.snapshot("reset-geometry-2-reset");
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    assert_eq!(committed(&ui), edited);
    assert_eq!(ui.editor.edits.borrow().guides(), &guides);

    // Done commits it as the tool's one Crop step; Reset Crop alone keeps
    // Transform and Lens.
    ui.key('r');
    ui.render();
    crop.invoke_reset();
    assert_eq!(
        live(&ui).warp_sliders(),
        edited.adjustments.geometry.warp_sliders()
    );
    assert!(!live(&ui).profile_corrections);
    commands
        .execute("develop.reset_geometry", &serde_json::Value::Null)
        .expect("in the tool");
    assert!(crop.get_active());
    assert_eq!(live(&ui), reset);
    ui.press_key(Key::Return);
    assert_eq!(ui.steps(), (5, 5));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Crop"));
    assert_eq!(committed(&ui).adjustments.geometry, reset);
    assert!(committed(&ui).guides.is_empty());
    ui.app.invoke_undo();
    assert_eq!(committed(&ui), edited);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// `ui.inspect`'s crop view: zoom, fit, the fitted rect and the photo on
/// screen.
fn crop_view(ui: &Harness) -> serde_json::Value {
    ui.editor.inspect_crop_view().expect("the crop tool's view")
}

fn rect_of(value: &serde_json::Value) -> develop_pyramid::RectF {
    let at = |index: usize| value[index].as_f64().expect("a number");
    develop_pyramid::RectF::new(at(0), at(1), at(2), at(3))
}

pub(super) fn crop_view_fits_the_turned_photo_and_holds_still_while_straightening() {
    let (mut ui, workspace, origin) = crop_view_harness("crop-fit-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let develop_fit = ui.editor.develop.view_state().expect("Develop's view");
    let develop_width = f64::from(IMAGE.0) * develop_fit.zoom();

    // R: the photo, not the whole tool square, fills the viewport inside a
    // margin for the handles, about as large as Develop's Fit (the
    // toolbar takes some height).
    ui.key('r');
    ui.render();
    ui.editor.publish_crop();
    let level = crop_view(&ui);
    let viewport = (
        level["viewport"][0].as_f64().unwrap(),
        level["viewport"][1].as_f64().unwrap(),
    );
    let photo = rect_of(&level["photo_on_screen"]);
    assert_eq!(level["fit"], true);
    assert_eq!(level["photo_on_screen"], level["fit_rect_on_screen"]);
    let margin = crate::crop::FIT_MARGIN;
    assert!(
        (photo.width() - (viewport.0 - 2.0 * margin)).abs() < 0.5
            || (photo.height() - (viewport.1 - 2.0 * margin)).abs() < 0.5,
        "{level}"
    );
    assert!((photo.center().0 - viewport.0 * 0.5).abs() < 0.5);
    assert!((photo.center().1 - viewport.1 * 0.5).abs() < 0.5);
    // Develop's Fit in the same viewport, less the margin: the crop
    // toolbar is all that makes the photo smaller than in Develop.
    let same_fit = (viewport.0 / f64::from(IMAGE.0)).min(viewport.1 / f64::from(IMAGE.1));
    assert!(
        photo.width() > 0.9 * f64::from(IMAGE.0) * same_fit,
        "{level}"
    );
    assert!(
        photo.width() > 0.7 * develop_width,
        "{level} vs {develop_width}"
    );
    // The whole square would show the photo at about 55-60 % of that.
    let side = f64::from(IMAGE.0).hypot(f64::from(IMAGE.1)).ceil();
    assert!(photo.width() > 1.3 * f64::from(IMAGE.0) * viewport.0.min(viewport.1) / side);
    // The crop's corners are on the photo, so its handles are on screen.
    assert!((f64::from(crop.get_x0()) - photo.x0).abs() < 0.5);
    assert!((f64::from(crop.get_y1()) - photo.y1).abs() < 0.5);
    ui.snapshot("crop-view-1-level");

    // While the straighten slider moves the view holds still, however far
    // it turns; on release it fits the turned photo.
    let held = ui.editor.develop.view_state().unwrap();
    crop.invoke_straighten_changed(8.0);
    crop.invoke_straighten_changed(20.0);
    let during = ui.editor.develop.view_state().unwrap();
    assert_eq!(
        (during.zoom(), during.center()),
        (held.zoom(), held.center())
    );
    ui.snapshot("crop-view-2-turning");
    crop.invoke_straighten_released();
    let turned = crop_view(&ui);
    let fitted = rect_of(&turned["fit_rect"]);
    let (sin, cos) = 20_f64.to_radians().sin_cos();
    let (w, h) = (f64::from(IMAGE.0), f64::from(IMAGE.1));
    assert!(
        (fitted.width() - (w * cos + h * sin)).abs() < 1.0,
        "{turned}"
    );
    assert!((fitted.height() - (w * sin + h * cos)).abs() < 1.0);
    let zoom_20 = turned["zoom"].as_f64().unwrap();
    assert!(zoom_20 < held.zoom());
    let shown = rect_of(&turned["photo_on_screen"]);
    assert!(
        shown.x0 >= margin - 0.5 && shown.y0 >= margin - 0.5,
        "{turned}"
    );
    assert!(shown.x1 <= viewport.0 - margin + 0.5 && shown.y1 <= viewport.1 - margin + 0.5);
    ui.snapshot("crop-view-3-turned");

    // Back to level, the view keeps the largest turn's fit: it does not
    // breathe.
    crop.invoke_straighten_changed(0.0);
    crop.invoke_straighten_released();
    assert_eq!(crop_view(&ui)["zoom"].as_f64(), Some(zoom_20));

    // A drag outside the crop straightens and holds the view too; so does
    // a handle drag.
    let middle = (crop.get_y0() + crop.get_y1()) / 2.0;
    let outside = (origin.0 + crop.get_x0() - 30.0, origin.1 + middle);
    ui.press(outside.0, outside.1);
    for step in 1..=4 {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(outside.0, outside.1 + 10.0 * step as f32),
        });
        let view = ui.editor.develop.view_state().unwrap();
        assert_eq!(view.zoom(), zoom_20, "held during the drag");
    }
    assert!(crop.get_straighten().abs() > 1.0, "the drag straightened");
    ui.release(outside.0, outside.1 + 40.0);
    ui.wait(1_000);
    assert_eq!(crop_view(&ui)["zoom"].as_f64(), Some(zoom_20));

    // A quarter turn fits the turned photo afresh.
    crop.invoke_straighten_reset();
    crop.invoke_rotate(true);
    let portrait = crop_view(&ui);
    let fitted = rect_of(&portrait["fit_rect"]);
    assert!(fitted.height() > fitted.width(), "{portrait}");
    assert!((fitted.width() - h).abs() < 1.0);
    ui.snapshot("crop-view-4-portrait");
    ui.press_key(Key::Escape);
    let _ = std::fs::remove_dir_all(&workspace);
}

pub(super) fn crop_view_zooms_and_pans_and_its_handles_ruler_and_guides_still_hit() {
    let (mut ui, workspace, origin) = crop_view_harness("crop-zoom-check");
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let ruler = app.global::<RulerState>();
    let guides = app.global::<GuidesState>();
    let zoom = |ui: &Harness| ui.editor.develop.view_state().unwrap().zoom();
    let center = |ui: &Harness| ui.editor.develop.view_state().unwrap().center();
    let scroll = |ui: &Harness, at: (f32, f32), dx: f32, dy: f32| {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(at.0, at.1),
        });
        ui.dispatch(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(at.0, at.1),
            delta_x: dx,
            delta_y: dy,
        });
    };
    let drag = |ui: &mut Harness, from: (f32, f32), by: (f32, f32), snapshot: Option<&str>| {
        ui.press(from.0, from.1);
        for step in 1..=4 {
            let t = step as f32 / 4.0;
            ui.dispatch(WindowEvent::PointerMoved {
                position: LogicalPosition::new(from.0 + by.0 * t, from.1 + by.1 * t),
            });
        }
        if let Some(stage) = snapshot {
            ui.snapshot(stage);
        }
        ui.release(from.0 + by.0, from.1 + by.1);
        ui.wait(1_000);
    };

    ui.key('r');
    ui.render();
    ui.editor.publish_crop();
    let fit = zoom(&ui);
    assert!(fit < 0.5);

    // Z: 100 % where the pointer is, and back; F and Cmd-0 fit; Cmd-1 and
    // Cmd-2 are 100 % and 1:2. A click on the photo never zooms.
    let middle = (
        origin.0 + crop.get_x0() + 60.0,
        origin.1 + crop.get_y0() + 80.0,
    );
    ui.click(middle.0, middle.1);
    assert_eq!(zoom(&ui), fit, "clicks belong to the crop tool");
    ui.key('z');
    assert_eq!(zoom(&ui), 1.0);
    assert_eq!(crop_view(&ui)["fit"], false);
    ui.key('z');
    assert_eq!(zoom(&ui), fit);
    ui.shortcut(&[Key::Control], '2');
    assert_eq!(zoom(&ui), 0.5);
    ui.key('f');
    assert_eq!(zoom(&ui), fit);
    ui.shortcut(&[Key::Control], '1');
    assert_eq!(zoom(&ui), 1.0);

    // A two-finger drag pans at 100 %, as far as the photo and a margin.
    let before = center(&ui);
    scroll(&ui, middle, 40.0, 30.0);
    let after = center(&ui);
    assert!(
        after.0 < before.0 && after.1 < before.1,
        "{before:?} -> {after:?}"
    );
    for _ in 0..40 {
        scroll(&ui, middle, 400.0, 400.0);
    }
    let corner = crop_view(&ui);
    let photo = rect_of(&corner["photo_on_screen"]);
    assert!(
        (photo.x0 - crate::crop::FIT_MARGIN).abs() < 0.5
            && (photo.y0 - crate::crop::FIT_MARGIN).abs() < 0.5,
        "{corner}"
    );
    ui.snapshot("crop-zoom-1-corner");

    // The top-left handle is where it is drawn, the size it always is: a
    // drag takes its corner to the pointer, pixel for pixel.
    let handle = (origin.0 + crop.get_x0(), origin.1 + crop.get_y0());
    let rect_before = (crop.get_x0(), crop.get_y0(), crop.get_x1(), crop.get_y1());
    drag(
        &mut ui,
        (handle.0 + 3.0, handle.1 + 3.0),
        (50.0, 50.0),
        None,
    );
    assert!(crop.get_changed());
    assert!(
        (crop.get_x0() - (rect_before.0 + 53.0)).abs() < 1.0,
        "{rect_before:?} -> {}",
        crop.get_x0()
    );
    // The original ratio holds.
    let tall = IMAGE.1 as f32 / IMAGE.0 as f32;
    assert!(
        (crop.get_y0() - (rect_before.1 + 53.0 * tall)).abs() < 1.0,
        "{}",
        crop.get_y0()
    );
    assert_eq!(zoom(&ui), 1.0, "a handle drag keeps the zoom");

    // The ruler at 100 %: scrolling over it pans, and a line 4° off levels
    // the photo as at Fit.
    ui.key('l');
    assert!(ruler.get_active());
    let before = center(&ui);
    scroll(&ui, middle, -60.0, -60.0);
    assert_ne!(center(&ui), before, "scrolling over the ruler pans");
    let tilt = 4_f32.to_radians().tan();
    let from = (origin.0 + 120.0, origin.1 + 160.0);
    drag(
        &mut ui,
        from,
        (300.0, 300.0 * tilt),
        Some("crop-zoom-2-ruler"),
    );
    assert!(!ruler.get_active());
    assert!(
        (crop.get_straighten() + 4.0).abs() < 0.05,
        "{}",
        crop.get_straighten()
    );
    assert_eq!(zoom(&ui), 1.0);

    // A guide at 100 %: its end is hit within a few pixels on screen, and
    // a press there moves it.
    ui.key('g');
    assert!(guides.get_active());
    drag(
        &mut ui,
        (origin.0 + 200.0, origin.1 + 360.0),
        (6.0, -220.0),
        None,
    );
    assert_eq!(guides.get_verticals(), 1);
    let line = guides.get_guides().row_data(0).expect("a guide");
    let end = (origin.0 + line.x0, origin.1 + line.y0);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(end.0 - 6.0, end.1 - 6.0),
    });
    assert!(guides.get_over_end(), "the end is under the pointer");
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(end.0 - 20.0, end.1 - 20.0),
    });
    assert!(!guides.get_over_end(), "only within reach on screen");
    let start = ui.editor.inspect_guides()["guides"][0]["start"].clone();
    drag(
        &mut ui,
        (end.0 + 2.0, end.1),
        (-40.0, 0.0),
        Some("crop-zoom-3-guide"),
    );
    // The press grabbed the end rather than drawing a second guide (the
    // photo turns under it as the guide levels it).
    let after = ui.editor.inspect_guides();
    assert_eq!(after["guides"].as_array().map(Vec::len), Some(1), "{after}");
    assert_ne!(after["guides"][0]["start"], start);
    assert_eq!(zoom(&ui), 1.0);
    ui.press_key(Key::Escape);
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(crop_checks;
    crop_tool_keys_drag_presets_commit_and_cancel,
    crop_ruler_levels_or_plumbs_a_drawn_line_and_esc_leaves_it,
    crop_guides_solve_perspective_live_and_commit_one_step,
    crop_guides_are_kept_with_the_edit,
    crop_panel_replaces_the_develop_panel_and_fits_a_13_inch_screen,
    crop_icon_buttons_hint_their_action_and_key_after_a_moment,
    crop_corners_rotate_zone_is_on_screen_at_fit_and_turns_about_the_centre,
    crop_tool_applies_lens_and_transform_live_and_esc_reverts,
    reset_geometry_resets_the_framing_only_as_one_step,
    crop_view_fits_the_turned_photo_and_holds_still_while_straightening,
    crop_view_zooms_and_pans_and_its_handles_ruler_and_guides_still_hit,
);
