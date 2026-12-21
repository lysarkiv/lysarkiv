use super::*;

/// The Masks tool (#198): M swaps the Develop panel for the masks' list,
/// a drag on the photo draws a linear mask (L) or a radial one (E), the
/// pin moves it, the sliders preview and commit with named steps, I and H
/// invert and hide, O keeps the tint and Option shows it while held, and
/// Esc undoes everything since the tool opened.
pub(super) fn mask_tool_draws_moves_edits_and_cancels() {
    use crate::control::widgets;
    use develop_settings::MaskShape;
    let (mut ui, workspace, origin) = crop_view_harness("mask-tool-check");
    let app = ui.app.clone_strong();
    let state = app.global::<MaskState>();
    let masks = |ui: &Harness| ui.editor.edits.borrow().masks().to_vec();
    let label = |ui: &Harness| ui.editor.edits.borrow().undo_label().map(str::to_owned);
    let tool = |ui: &Harness| ui.editor.inspect_mask_tool().expect("the mask tool");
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
        ui.render();
    };

    // M opens the tool; Esc without changes records nothing.
    ui.render();
    ui.key('m');
    ui.render();
    assert!(state.get_active());
    assert!(widgets::find(&ui.app, "mask.done").is_ok());
    assert!(widgets::find(&ui.app, "slider.light.exposure").is_err());
    assert_eq!(tool(&ui)["selected"], serde_json::Value::Null);
    ui.press_key(Key::Escape);
    assert!(!state.get_active());
    assert!(
        !ui.app.global::<LibraryState>().get_active(),
        "Esc stays in Develop"
    );
    assert_eq!(ui.steps(), (0, 0));

    // L arms a linear mask; a drag down the photo draws it: one step,
    // selected, with its sliders.
    ui.key('m');
    ui.render();
    let canvas = widgets::find(&ui.app, "mask.canvas").expect("canvas");
    let (left, top, width, height) = canvas.rect();
    let at = |fx: f32, fy: f32| (left + width * fx, top + height * fy);
    ui.key('l');
    assert_eq!(state.get_armed(), "linear");
    assert_eq!(tool(&ui)["mode"], "linear");
    drag(&mut ui, at(0.5, 0.2), at(0.5, 0.5));
    assert_eq!(masks(&ui).len(), 1, "{:?}", masks(&ui));
    assert_eq!(label(&ui).as_deref(), Some("Add Linear Mask"));
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(state.get_armed(), "", "arming lasts for one mask");
    assert_eq!(state.get_selected(), 0);
    assert_eq!(masks(&ui)[0].name, "Linear 1");
    assert!(widgets::find(&ui.app, "slider.mask.exposure").is_ok());
    let inspected = tool(&ui);
    assert_eq!(inspected["selected"], 0);
    assert_eq!(inspected["on_screen"].as_array().map(Vec::len), Some(1));
    ui.snapshot("mask-1-linear");

    // E and a drag draw a radial mask beside it, which is selected.
    ui.key('e');
    assert_eq!(state.get_armed(), "radial");
    drag(&mut ui, at(0.25, 0.6), at(0.4, 0.8));
    assert_eq!(masks(&ui).len(), 2);
    assert_eq!(label(&ui).as_deref(), Some("Add Radial Mask"));
    assert_eq!(masks(&ui)[1].name, "Radial 1");
    assert_eq!(state.get_selected(), 1);
    assert!(widgets::find(&ui.app, "slider.mask.feather").is_ok());
    let before = masks(&ui)[1].shape;

    // Dragging its pin moves it: one step.
    let pin = tool(&ui)["on_screen"][1]["pin"].clone();
    let pin = (
        origin.0 + pin[0].as_f64().expect("pin x") as f32,
        origin.1 + pin[1].as_f64().expect("pin y") as f32,
    );
    drag(&mut ui, pin, (pin.0 + 40.0, pin.1));
    assert_eq!(label(&ui).as_deref(), Some("Move Mask"));
    let MaskShape::Radial { centre: was, .. } = before else {
        panic!("{before:?}")
    };
    let MaskShape::Radial { centre: now, .. } = masks(&ui)[1].shape else {
        panic!("{:?}", masks(&ui)[1].shape)
    };
    assert!(now.x > was.x, "{was:?} -> {now:?}");
    assert_eq!(ui.steps(), (3, 3));

    // The Exposure slider previews while dragged and commits on release.
    state.invoke_control_changed("mask.exposure".into(), 1.0);
    assert_eq!(ui.steps(), (3, 3), "a slider drag previews");
    assert!((masks(&ui)[1].edits.exposure - 1.0).abs() < 1e-6);
    state.invoke_control_released("mask.exposure".into());
    assert_eq!(label(&ui).as_deref(), Some("Mask Exposure"));
    assert_eq!(ui.steps(), (4, 4));
    // So does the radial mask's Feather.
    state.invoke_control_changed("mask.feather".into(), 20.0);
    state.invoke_control_released("mask.feather".into());
    assert_eq!(label(&ui).as_deref(), Some("Mask Feather"));
    ui.render();
    ui.snapshot("mask-2-radial-exposure");

    // I inverts, H hides; each is a step.
    ui.key('i');
    assert!(masks(&ui)[1].invert);
    assert_eq!(label(&ui).as_deref(), Some("Invert Mask"));
    ui.key('h');
    assert!(!masks(&ui)[1].visible);
    assert_eq!(label(&ui).as_deref(), Some("Hide Mask"));
    ui.key('h');
    assert!(masks(&ui)[1].visible);
    assert_eq!(ui.steps(), (8, 8));

    // Option held shows the tint; O keeps it on.
    assert_eq!(tool(&ui)["overlay"]["shown"], false);
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Alt.into(),
    });
    assert_eq!(tool(&ui)["overlay"]["held"], true);
    assert_eq!(tool(&ui)["overlay"]["shown"], true);
    assert!(state.get_tinted());
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::Alt.into(),
    });
    assert_eq!(tool(&ui)["overlay"]["shown"], false);
    ui.key('o');
    assert_eq!(tool(&ui)["overlay"]["kept"], true);
    assert_eq!(tool(&ui)["overlay"]["shown"], true);
    ui.render();
    ui.snapshot("mask-3-overlay");
    ui.key('o');
    assert_eq!(tool(&ui)["overlay"]["shown"], false);

    // A click on a pin selects that mask; Delete removes it.
    let pin = tool(&ui)["on_screen"][0]["pin"].clone();
    ui.click(
        origin.0 + pin[0].as_f64().expect("pin x") as f32,
        origin.1 + pin[1].as_f64().expect("pin y") as f32,
    );
    assert_eq!(state.get_selected(), 0);
    ui.press_key(Key::Delete);
    assert_eq!(masks(&ui).len(), 1);
    assert_eq!(masks(&ui)[0].name, "Radial 1");

    // K arms the brush, which stays armed: the first drag adds a brush
    // mask with its stroke, the next paints on it, X erases, - shrinks.
    ui.key('k');
    assert_eq!(state.get_armed(), "brush");
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(at(0.3, 0.3).0, at(0.3, 0.3).1),
    });
    assert_ne!(state.get_brush_outline(), "", "the outline follows");
    let strokes = |ui: &Harness| match masks(ui)[1].shape {
        MaskShape::Brush { strokes } => strokes.strokes(),
        shape => panic!("{shape:?}"),
    };
    drag(&mut ui, at(0.2, 0.3), at(0.6, 0.35));
    assert_eq!(masks(&ui).len(), 2);
    assert_eq!(masks(&ui)[1].name, "Brush 1");
    assert_eq!(label(&ui).as_deref(), Some("Add Brush Mask"));
    assert_eq!(state.get_selected(), 1);
    assert_eq!(state.get_armed(), "brush", "the brush stays armed");
    assert_eq!(strokes(&ui).len(), 1);
    assert!(strokes(&ui)[0].points.len() >= 2);
    assert_eq!(tool(&ui)["painting"], false);
    drag(&mut ui, at(0.3, 0.5), at(0.5, 0.55));
    assert_eq!(masks(&ui).len(), 2);
    assert_eq!(label(&ui).as_deref(), Some("Brush Stroke"));
    ui.key('x');
    assert!(state.get_erase());
    assert_eq!(tool(&ui)["brush"]["erase"], true);
    let radius = tool(&ui)["brush"]["radius"].as_f64().expect("radius");
    ui.key('-');
    let smaller = tool(&ui)["brush"]["radius"].as_f64().expect("radius");
    assert!(
        (smaller / radius - 0.8).abs() < 1e-4,
        "{radius} -> {smaller}"
    );
    drag(&mut ui, at(0.4, 0.3), at(0.4, 0.4));
    assert_eq!(label(&ui).as_deref(), Some("Erase Stroke"));
    assert_eq!(strokes(&ui).len(), 3);
    assert!(strokes(&ui)[2].erase && !strokes(&ui)[1].erase);
    assert_eq!(ui.steps(), (12, 12));
    ui.render();
    ui.snapshot("mask-4-brush");
    ui.key('x');
    ui.key('k');
    assert_eq!(state.get_armed(), "");
    assert!(!state.get_erase());

    // While the tool is open it takes every key (G does not leave
    // Develop); Esc undoes everything since it opened.
    ui.key('g');
    assert!(state.get_active());
    assert!(!ui.app.global::<LibraryState>().get_active());
    ui.press_key(Key::Escape);
    assert!(!state.get_active());
    assert!(masks(&ui).is_empty());
    assert_eq!(ui.steps().0, 0);

    // Done keeps them: M, E, a click (a quarter-size circle), Return.
    ui.key('m');
    ui.key('e');
    ui.click(at(0.5, 0.5).0, at(0.5, 0.5).1);
    assert_eq!(label(&ui).as_deref(), Some("Add Radial Mask"));
    ui.press_key(Key::Return);
    assert!(!state.get_active());
    assert_eq!(
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .masks
            .len(),
        1
    );
    // The tool swaps with Crop and Spot Removal, keeping the mask.
    ui.key('m');
    ui.key('r');
    assert!(!state.get_active());
    assert!(app.global::<CropState>().get_active());
    ui.key('m');
    assert!(state.get_active());
    assert!(!app.global::<CropState>().get_active());
    ui.key('q');
    assert!(!state.get_active());
    assert!(app.global::<SpotState>().get_active());
    ui.press_key(Key::Escape);
    assert_eq!(masks(&ui).len(), 1, "each swap kept the mask");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Masks panel replaces the Develop panel and, with a radial mask
/// selected (its sliders and Shape rows), fits a 13" screen above its
/// pinned footer.
pub(super) fn mask_panel_replaces_the_develop_panel_and_fits_a_13_inch_screen() {
    use crate::control::widgets;
    let (mut ui, workspace, _library) = lens_crop_harness("mask-panel-check");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    let commands = Rc::clone(&ui.editor.commands);
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    ui.render();
    let viewport = rect(&ui, "develop.viewport");
    assert!(shown(&ui, "develop.masks"), "the title bar's Masks button");

    // Sixteen masks is the most: the list scrolls.
    for index in 0..16 {
        let shape = if index % 2 == 0 { "linear" } else { "radial" };
        commands
            .execute("develop.mask.add", &serde_json::json!({ "kind": shape }))
            .expect("add");
    }
    let click = |ui: &mut Harness, id: &str| {
        let at = widgets::find(&ui.app, id).expect(id).point(0.5, 0.5);
        ui.click(at.x, at.y);
        ui.render();
    };
    click(&mut ui, "develop.masks");
    assert!(ui.app.global::<MaskState>().get_active());
    commands
        .execute("develop.mask.select", &serde_json::json!({ "index": 15 }))
        .expect("select");
    ui.render();
    const PANEL: [&str; 25] = [
        "mask.list",
        "mask.add.linear",
        "mask.add.radial",
        "mask.add.brush",
        "mask.overlay",
        "mask.erase",
        "mask.heading",
        "mask.invert",
        "mask.reset_edits",
        "mask.delete",
        "slider.mask.amount",
        "slider.mask.exposure",
        "slider.mask.contrast",
        "slider.mask.highlights",
        "slider.mask.shadows",
        "slider.mask.temperature",
        "slider.mask.tint",
        "slider.mask.saturation",
        "slider.mask.texture",
        "slider.mask.clarity",
        "mask.section.components",
        "mask.component.add",
        "slider.mask.feather",
        "mask.cancel",
        "mask.done",
    ];
    for id in PANEL {
        assert!(shown(&ui, id), "{id} shows while masking");
    }
    for id in [
        "slider.light.exposure",
        "develop.section.light",
        "develop.section.histogram",
        "develop.white_balance.mode",
    ] {
        assert!(!shown(&ui, id), "{id} is hidden while masking");
    }
    assert!(shown(&ui, "develop.undo"), "each mask change is a step");
    assert_eq!(
        rect(&ui, "develop.viewport"),
        viewport,
        "nothing under the photo"
    );
    ui.snapshot("mask-panel-1-open");

    // On a 13" MacBook every control shows above the pinned footer, which
    // ends inside the window, with Larger Text (#264) too.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    for larger in [true, false] {
        appearance::apply_text_size(&ui.app, larger);
        let (_, footer_top, ..) = rect(&ui, "mask.cancel");
        for id in PANEL[..PANEL.len() - 2]
            .iter()
            .chain(&["slider.mask.roundness"])
        {
            let (_, top, _, height) = rect(&ui, id);
            assert!(
                top + height <= footer_top,
                "{id} ends at {} below the footer at {footer_top} (larger: {larger})",
                top + height
            );
        }
        let (_, top, _, height) = rect(&ui, "mask.done");
        assert!(top + height <= 891.0, "Done ends at {}", top + height);
    }

    // The brush armed over the selected radial adds its own rows: the
    // tallest the panel gets, and it still fits.
    commands
        .execute("develop.mask.draw", &serde_json::json!({ "kind": "brush" }))
        .expect("the brush");
    assert_eq!(ui.app.global::<MaskState>().get_armed(), "brush");
    let brush = [
        "mask.section.brush",
        "slider.brush.size",
        "slider.brush.feather",
        "slider.brush.flow",
    ];
    let (_, footer_top, ..) = rect(&ui, "mask.cancel");
    for id in PANEL[..PANEL.len() - 2]
        .iter()
        .chain(&["slider.mask.roundness"])
        .chain(&brush)
    {
        let (_, top, _, height) = rect(&ui, id);
        assert!(
            top + height <= footer_top,
            "{id} ends at {} below the footer at {footer_top} with the brush",
            top + height
        );
    }
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();
    ui.snapshot("mask-panel-2-brush");
    ui.key('k');
    assert!(!shown(&ui, "mask.section.brush"), "only while armed");

    // A seventeenth is refused, by key and by command.
    ui.key('l');
    assert_eq!(ui.app.global::<MaskState>().get_armed(), "");
    assert!(
        commands
            .execute(
                "develop.mask.draw",
                &serde_json::json!({ "kind": "radial" })
            )
            .is_err()
    );

    // Done: the Develop panel is back.
    click(&mut ui, "mask.done");
    assert!(!ui.app.global::<MaskState>().get_active());
    assert!(shown(&ui, "slider.light.exposure"));
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Every Masks panel slider follows the pointer through a drag of many
/// small moves, as a Develop slider does (#226): the value moves by the
/// distance dragged over the track's travel times its span, and the drag
/// is one undo step. Rebuilding the rows on every change used to recreate
/// the slider under the pointer, so only the first move counted.
pub(super) fn mask_sliders_follow_the_pointer_through_a_drag_like_develop_sliders() {
    use crate::control::widgets;
    let (mut ui, workspace, _library) = lens_crop_harness("mask-slider-drag-check");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    let commands = Rc::clone(&ui.editor.commands);
    ui.render();
    let handle = ui
        .app
        .global::<crate::DevelopMetrics>()
        .get_slider_knob_hover();
    // Drags `id` by 30 % of its track in 5 px moves and returns the value
    // it should reach, the value it reached and its span.
    let drag = |ui: &mut Harness, id: &str| {
        // Scroll the panel until the slider is in view, as a user would.
        let footer = widgets::find(&ui.app, "mask.done").map_or(f32::MAX, |done| done.rect().1);
        for _ in 0..20 {
            let (_, y, _, height) = widgets::find(&ui.app, id).expect(id).rect();
            if y + height <= footer - 8.0 {
                break;
            }
            let at = widgets::find(&ui.app, id).expect(id).point(0.5, 0.0);
            ui.dispatch(WindowEvent::PointerScrolled {
                position: LogicalPosition::new(at.x, footer - 60.0),
                delta_x: 0.0,
                delta_y: -60.0,
            });
            ui.render();
        }
        let slider = widgets::find(&ui.app, id).expect(id);
        let json = slider.to_json();
        let number = |json: &serde_json::Value, key: &str| {
            json[key]
                .as_f64()
                .unwrap_or_else(|| panic!("{id}: {key} in {json}")) as f32
        };
        let (value, minimum, maximum) = (
            number(&json, "value"),
            number(&json, "minimum"),
            number(&json, "maximum"),
        );
        let (_, _, width, _) = slider.rect();
        let travel = width - handle;
        // Away from the nearer end, so the drag never clamps.
        let pixels = (0.3 * travel).round();
        let pixels = if value - minimum > maximum - value {
            -pixels
        } else {
            pixels
        };
        let expected = value + pixels / travel * (maximum - minimum);
        let from = slider.point(0.5, 0.5);
        let to = LogicalPosition::new(from.x + pixels, from.y);
        for (delay, event) in widgets::drag(from, to, PointerEventButton::Left) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
            ui.render();
        }
        let reached = number(&widgets::find(&ui.app, id).expect(id).to_json(), "value");
        (expected, reached, maximum - minimum)
    };
    let check = |id: &str, (expected, reached, span): (f32, f32, f32)| {
        assert!(
            (reached - expected).abs() <= 0.01 * span,
            "{id} reached {reached}, the pointer {expected}"
        );
    };

    // The Develop slider this is measured against.
    let (steps, _) = ui.steps();
    check(
        "slider.light.exposure",
        drag(&mut ui, "slider.light.exposure"),
    );
    assert_eq!(ui.steps().0, steps + 1);

    commands
        .execute("develop.mask.add", &serde_json::json!({ "kind": "radial" }))
        .expect("add");
    let at = widgets::find(&ui.app, "develop.masks")
        .expect("the Masks button")
        .point(0.5, 0.5);
    ui.click(at.x, at.y);
    ui.render();
    assert!(ui.app.global::<MaskState>().get_active());
    commands
        .execute("develop.mask.select", &serde_json::json!({ "index": 0 }))
        .expect("select");
    ui.render();
    for id in [
        "slider.mask.amount",
        "slider.mask.exposure",
        "slider.mask.contrast",
        "slider.mask.highlights",
        "slider.mask.shadows",
        "slider.mask.temperature",
        "slider.mask.tint",
        "slider.mask.saturation",
        "slider.mask.texture",
        "slider.mask.clarity",
        "slider.mask.feather",
        "slider.mask.roundness",
    ] {
        let (steps, _) = ui.steps();
        check(id, drag(&mut ui, id));
        assert_eq!(ui.steps().0, steps + 1, "{id}: one step per drag");
    }
    // The dragged slider keeps the keyboard focus: arrow keys nudge it a
    // step each, one undo step per press, as in the Develop panel.
    let value = |ui: &Harness| {
        widgets::find(&ui.app, "slider.mask.exposure")
            .expect("exposure")
            .to_json()["value"]
            .as_f64()
            .expect("value")
    };
    let (steps, _) = ui.steps();
    commands
        .execute("develop.mask.set", &serde_json::json!({ "exposure": 0.0 }))
        .expect("set");
    ui.render();
    let (expected, reached, span) = drag(&mut ui, "slider.mask.exposure");
    check("slider.mask.exposure", (expected, reached, span));
    let before = value(&ui);
    for _ in 0..3 {
        ui.dispatch(WindowEvent::KeyPressed {
            text: Key::RightArrow.into(),
        });
        ui.dispatch(WindowEvent::KeyReleased {
            text: Key::RightArrow.into(),
        });
        ui.render();
    }
    assert!(
        (value(&ui) - before - 0.3).abs() < 1e-3,
        "three nudges from {before} reached {}",
        value(&ui)
    );
    assert_eq!(ui.steps().0, steps + 5, "the set, the drag, three nudges");

    // A range component's sliders, with the Components list in the panel;
    // the list's rows stay the same model through the drags.
    for (component, kind, ids) in [
        (1, "luminance", &["slider.mask.low", "slider.mask.high"][..]),
        (
            2,
            "colour",
            &[
                "slider.mask.hue",
                "slider.mask.colour_saturation",
                "slider.mask.range",
            ][..],
        ),
    ] {
        commands
            .execute(
                "develop.mask.component.add",
                &serde_json::json!({ "kind": kind }),
            )
            .expect(kind);
        commands
            .execute(
                "develop.mask.select",
                &serde_json::json!({ "index": 0, "component": component }),
            )
            .expect("select the range");
        ui.render();
        let state = ui.app.global::<MaskState>();
        assert_eq!(state.get_component(), component);
        let components = state.get_components();
        let shape = state.get_shape();
        for id in ids {
            let (steps, _) = ui.steps();
            check(id, drag(&mut ui, id));
            assert_eq!(ui.steps().0, steps + 1, "{id}: one step per drag");
        }
        let state = ui.app.global::<MaskState>();
        assert!(
            components == state.get_components() && shape == state.get_shape(),
            "{kind}: the rows update in place"
        );
    }

    // The brush's own settings (not edits, so no undo step).
    commands
        .execute("develop.mask.draw", &serde_json::json!({ "kind": "brush" }))
        .expect("the brush");
    ui.render();
    for id in [
        "slider.brush.size",
        "slider.brush.feather",
        "slider.brush.flow",
    ] {
        check(id, drag(&mut ui, id));
    }
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Masked local adjustments by command (#198): `develop.mask.add`, `set`,
/// `shape` and `remove` each make one named undo step on the last mask (or
/// the one given), parameters of the other kind and missing masks are
/// errors, and the masks reach the edit parameters the renderer gets.
pub(super) fn mask_commands_make_one_step_each_and_reach_the_render() {
    use develop_settings::{MaskPoint, MaskShape};

    let workspace =
        std::env::temp_dir().join(format!("desktop-masks-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let ui = Harness::new(&catalog, &source);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name: &str, params: serde_json::Value| commands.execute(name, &params);
    let undo_label = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .undo_label()
            .map(str::to_owned)
            .unwrap_or_default()
    };
    let rendered = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .edit_parameters()
            .expect("edits")
            .masks
            .len()
    };

    let steps = ui.steps().0;
    run(
        "develop.mask.add",
        serde_json::json!({ "kind": "linear", "start_y": 0.1, "end_y": 0.45 }),
    )
    .expect("add linear");
    run("develop.mask.add", serde_json::json!({ "kind": "radial" })).expect("add radial");
    assert_eq!(ui.steps().0, steps + 2);
    assert_eq!(undo_label(&ui), "Add Radial Mask");
    assert_eq!(rendered(&ui), 0, "masks without edits render nothing");
    {
        let edits = ui.editor.edits.borrow();
        let masks = edits.masks();
        assert_eq!(
            masks
                .iter()
                .map(|mask| mask.name.as_str())
                .collect::<Vec<_>>(),
            ["Linear 1", "Radial 1"]
        );
        assert_eq!(
            masks[0].shape,
            MaskShape::Linear {
                start: MaskPoint::new(0.5, 0.1),
                end: MaskPoint::new(0.5, 0.45),
            }
        );
    }

    run(
        "develop.mask.set",
        serde_json::json!({ "index": 0, "exposure": -0.754, "highlights": -40 }),
    )
    .expect("set");
    assert_eq!(undo_label(&ui), "Edit Mask");
    run("develop.mask.set", serde_json::json!({ "shadows": 30 })).expect("set last");
    assert_eq!(undo_label(&ui), "Mask Shadows");
    run("develop.mask.set", serde_json::json!({ "invert": true })).expect("invert");
    assert_eq!(undo_label(&ui), "Invert Mask");
    run("develop.mask.set", serde_json::json!({ "temperature": 35 })).expect("temp");
    assert_eq!(undo_label(&ui), "Mask Temp");
    run(
        "develop.mask.set",
        serde_json::json!({ "index": 0, "tint": -20 }),
    )
    .expect("tint");
    assert_eq!(undo_label(&ui), "Mask Tint");
    assert!(run("develop.mask.set", serde_json::json!({ "tint": 101 })).is_err());
    // Texture and Clarity (#198 step 4).
    run("develop.mask.set", serde_json::json!({ "texture": 45 })).expect("texture");
    assert_eq!(undo_label(&ui), "Mask Texture");
    run("develop.mask.set", serde_json::json!({ "clarity": -30 })).expect("clarity");
    assert_eq!(undo_label(&ui), "Mask Clarity");
    assert!(run("develop.mask.set", serde_json::json!({ "clarity": -101 })).is_err());
    assert_eq!(rendered(&ui), 2);
    {
        let edits = ui.editor.edits.borrow();
        let masks = edits.masks();
        assert_eq!(masks[0].edits.exposure, -0.75, "rounded as the slider");
        assert_eq!(masks[1].edits.shadows, 30.0);
        assert_eq!(masks[1].edits.temperature, 35.0);
        assert_eq!(masks[0].edits.tint, -20.0);
        assert_eq!(masks[1].edits.texture, 45.0);
        assert_eq!(masks[1].edits.clarity, -30.0);
        assert!(masks[1].invert);
        let inspected = crate::masks::inspect_masks(masks);
        assert_eq!(inspected[1]["kind"], "radial");
        assert_eq!(inspected[1]["renders"], true);
    }

    run(
        "develop.mask.shape",
        serde_json::json!({ "radius_x": 0.2, "radius_y": 0.1 }),
    )
    .expect("resize");
    assert_eq!(undo_label(&ui), "Resize Mask");
    run(
        "develop.mask.shape",
        serde_json::json!({ "angle": 30, "feather": 80 }),
    )
    .expect("reshape");
    assert_eq!(undo_label(&ui), "Reshape Mask");
    let steps = ui.steps().0;
    assert!(run("develop.mask.shape", serde_json::json!({ "start_x": 0.2 })).is_err());
    assert!(
        run(
            "develop.mask.shape",
            serde_json::json!({ "index": 0, "radius_x": 0.2 })
        )
        .is_err()
    );
    assert!(
        run(
            "develop.mask.set",
            serde_json::json!({ "index": 5, "contrast": 10 })
        )
        .is_err()
    );
    assert!(run("develop.mask.set", serde_json::json!({ "exposure": 9 })).is_err());
    assert_eq!(ui.steps().0, steps, "errors make no step");

    run("develop.mask.remove", serde_json::json!({ "index": 0 })).expect("remove");
    assert_eq!(undo_label(&ui), "Delete Mask");
    assert_eq!(rendered(&ui), 1);
    run("develop.mask.remove", serde_json::json!({})).expect("remove last");
    assert!(ui.editor.edits.borrow().masks().is_empty());
    assert!(run("develop.mask.remove", serde_json::json!({})).is_err());
    ui.editor.undo();
    assert_eq!(ui.editor.edits.borrow().masks().len(), 1);
    for _ in 0..image_domain::MAX_MASKS - 1 {
        run("develop.mask.add", serde_json::json!({ "kind": "linear" })).expect("add");
    }
    assert!(run("develop.mask.add", serde_json::json!({ "kind": "linear" })).is_err());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Brush masks by command (#198, step 5): `develop.mask.add` makes an
/// empty one, which renders nothing; `develop.mask.stroke` paints and
/// erases as one named step each; shape parameters and strokes on other
/// kinds are errors; and `develop.mask.brush` and `develop.mask.erase` set
/// the tool's brush, which `ui.inspect` reports.
pub(super) fn brush_commands_paint_erase_and_set_the_brush() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-brush-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let ui = Harness::new(&catalog, &source);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name: &str, params: serde_json::Value| commands.execute(name, &params);
    let undo_label = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .undo_label()
            .map(str::to_owned)
            .unwrap_or_default()
    };
    let rendered = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .edit_parameters()
            .expect("edits")
            .masks
            .len()
    };
    let inspected = |ui: &Harness| crate::masks::inspect_masks(ui.editor.edits.borrow().masks());

    run("develop.mask.add", serde_json::json!({ "kind": "brush" })).expect("add");
    assert_eq!(undo_label(&ui), "Add Brush Mask");
    run("develop.mask.set", serde_json::json!({ "exposure": 1.0 })).expect("set");
    assert_eq!(rendered(&ui), 0, "nothing painted renders nothing");
    assert_eq!(inspected(&ui)[0]["renders"], false);

    let steps = ui.steps().0;
    run(
        "develop.mask.stroke",
        serde_json::json!({ "points": "0.2,0.5 0.5,0.52 0.8,0.5", "radius": 0.05, "flow": 80 }),
    )
    .expect("stroke");
    assert_eq!(undo_label(&ui), "Brush Stroke");
    assert_eq!(rendered(&ui), 1);
    run(
        "develop.mask.stroke",
        serde_json::json!({ "points": "0.5,0.52", "radius": 0.02, "erase": true }),
    )
    .expect("erase");
    assert_eq!(undo_label(&ui), "Erase Stroke");
    assert_eq!(ui.steps().0, steps + 2);
    let strokes = inspected(&ui)[0]["strokes"].clone();
    assert_eq!(strokes.as_array().map(Vec::len), Some(2), "{strokes}");
    assert_eq!(strokes[0]["points"], 3);
    assert_eq!(strokes[0]["flow"], 80.0);
    assert_eq!(strokes[1]["erase"], true);
    assert_eq!(inspected(&ui)[0]["renders"], true);

    // Errors make no step.
    let steps = ui.steps().0;
    for (name, params) in [
        ("develop.mask.stroke", serde_json::json!({ "points": "" })),
        (
            "develop.mask.stroke",
            serde_json::json!({ "points": "0.5;0.5" }),
        ),
        (
            "develop.mask.stroke",
            serde_json::json!({ "points": "0.5,0.5", "radius": 2.0 }),
        ),
        ("develop.mask.shape", serde_json::json!({ "feather": 20 })),
        ("develop.mask.shape", serde_json::json!({ "centre_x": 0.4 })),
    ] {
        assert!(run(name, params.clone()).is_err(), "{name} {params}");
    }
    run("develop.mask.add", serde_json::json!({ "kind": "radial" })).expect("radial");
    let steps = steps + 1;
    assert!(
        run(
            "develop.mask.stroke",
            serde_json::json!({ "points": "0.5,0.5" })
        )
        .is_err(),
        "a radial takes no stroke"
    );
    assert_eq!(ui.steps().0, steps);
    run(
        "develop.mask.stroke",
        serde_json::json!({ "index": 0, "points": "0.3,0.3" }),
    )
    .expect("the brush by index");
    ui.editor.undo();
    ui.editor.undo();
    assert_eq!(ui.editor.edits.borrow().masks().len(), 1);

    // The tool's brush, while the Masks tool is open.
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    run("develop.mask.toggle", serde_json::json!({})).expect("open");
    assert!(ui.editor.inspect_mask_tool().is_some(), "the tool is open");
    let brush = |ui: &Harness| ui.editor.inspect_mask_tool().expect("the tool")["brush"].clone();
    run(
        "develop.mask.brush",
        serde_json::json!({ "radius": 0.1, "feather": 20, "flow": 40 }),
    )
    .expect("brush");
    run("develop.mask.brush", serde_json::json!({ "factor": 0.8 })).expect("smaller");
    let set = brush(&ui);
    assert!(
        (set["radius"].as_f64().expect("radius") - 0.08).abs() < 1e-6,
        "{set}"
    );
    assert_eq!(
        (set["feather"].clone(), set["flow"].clone()),
        (20.0.into(), 40.0.into())
    );
    assert_eq!(set["erase"], false);
    run("develop.mask.erase", serde_json::json!({})).expect("erase");
    assert_eq!(brush(&ui)["erase"], true);
    let steps = ui.steps().0;
    run(
        "develop.mask.stroke",
        serde_json::json!({ "points": "0.2,0.5" }),
    )
    .expect("an erasing stroke with the brush");
    assert_eq!(undo_label(&ui), "Erase Stroke");
    assert_eq!(ui.steps().0, steps + 1);
    let last = inspected(&ui)[0]["strokes"][2].clone();
    assert_eq!(last["erase"], true);
    assert_eq!(last["flow"], 40.0);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Range masks and components by command and in the panel (#198 step 6):
/// a luminance or colour mask on its own; a gradient combined with ranges,
/// a brush and shapes, each change one named step; errors for parameters
/// of another kind, a second brush, the cap and the first component's
/// mode; the combined mask in the render and the tint; and the panel's
/// Components list, the selected component's sliders and Pick, at 13".
pub(super) fn range_masks_and_components_by_command_and_in_the_panel() {
    use crate::control::widgets;
    use develop_settings::{MaskMode, MaskShape};

    let (mut ui, workspace, _library) = lens_crop_harness("mask-range-check");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name: &str, params: serde_json::Value| commands.execute(name, &params);
    let undo_label = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .undo_label()
            .map(str::to_owned)
            .unwrap_or_default()
    };
    let inspected = |ui: &Harness| crate::masks::inspect_masks(ui.editor.edits.borrow().masks());
    let mask = |ui: &Harness, index: usize| ui.editor.edits.borrow().masks()[index].clone();

    // A luminance mask on its own.
    run(
        "develop.mask.add",
        serde_json::json!({ "kind": "luminance", "low": 60, "feather": 10 }),
    )
    .expect("luminance");
    assert_eq!(undo_label(&ui), "Add Luminance Mask");
    assert_eq!(
        mask(&ui, 0).shape,
        MaskShape::Luminance {
            low: 60.0,
            high: 100.0,
            feather: 10.0
        }
    );
    assert_eq!(mask(&ui, 0).name, "Luminance 1");
    run("develop.mask.shape", serde_json::json!({ "high": 90 })).expect("high");
    assert_eq!(undo_label(&ui), "Luminance Range");
    let steps = ui.steps().0;
    for params in [
        serde_json::json!({ "hue": 30 }),
        serde_json::json!({ "start_x": 0.2 }),
        serde_json::json!({ "roundness": 20 }),
        serde_json::json!({ "low": 101 }),
    ] {
        assert!(
            run("develop.mask.shape", params.clone()).is_err(),
            "{params}"
        );
    }
    assert_eq!(ui.steps().0, steps, "errors make no step");

    // A gradient that spares the dark and the green.
    run(
        "develop.mask.add",
        serde_json::json!({ "kind": "linear", "end_y": 0.5 }),
    )
    .expect("linear");
    run("develop.mask.set", serde_json::json!({ "exposure": -1 })).expect("set");
    run(
        "develop.mask.component.add",
        serde_json::json!({ "kind": "luminance", "low": 40 }),
    )
    .expect("intersect a luminance range");
    assert_eq!(undo_label(&ui), "Add Luminance Component");
    run(
        "develop.mask.component.add",
        serde_json::json!({ "kind": "colour", "mode": "subtract", "hue": 120, "saturation": 30 }),
    )
    .expect("subtract a colour range");
    assert_eq!(undo_label(&ui), "Add Colour Component");
    run(
        "develop.mask.component.add",
        serde_json::json!({ "kind": "brush" }),
    )
    .expect("add a brush");
    let steps = ui.steps().0;
    assert!(
        run(
            "develop.mask.component.add",
            serde_json::json!({ "kind": "brush" })
        )
        .is_err(),
        "one brush"
    );
    assert!(
        run(
            "develop.mask.component.set",
            serde_json::json!({ "component": 0, "mode": "add" })
        )
        .is_err(),
        "the first has no mode"
    );
    assert!(
        run(
            "develop.mask.shape",
            serde_json::json!({ "component": 2, "start_x": 0.1 })
        )
        .is_err()
    );
    assert_eq!(ui.steps().0, steps, "errors make no step");
    run(
        "develop.mask.stroke",
        serde_json::json!({ "points": "0.5,0.2" }),
    )
    .expect("the stroke paints the brush component");
    assert_eq!(undo_label(&ui), "Brush Stroke");
    run(
        "develop.mask.component.set",
        serde_json::json!({ "component": 3, "mode": "subtract" }),
    )
    .expect("mode");
    assert_eq!(undo_label(&ui), "Component Mode");
    run(
        "develop.mask.shape",
        serde_json::json!({ "component": 2, "range": 50 }),
    )
    .expect("range");
    assert_eq!(undo_label(&ui), "Colour Range");
    let sky = mask(&ui, 1);
    assert_eq!(sky.kind(), "combined");
    assert_eq!(
        sky.components
            .iter()
            .map(|component| (component.mode, component.shape.kind()))
            .collect::<Vec<_>>(),
        [
            (MaskMode::Intersect, "luminance"),
            (MaskMode::Subtract, "colour"),
            (MaskMode::Subtract, "brush"),
        ]
    );
    assert_eq!(
        sky.component(2).and_then(|shape| shape.number("hue")),
        Some(120.0)
    );
    assert_eq!(
        sky.component(2).and_then(|shape| shape.number("range")),
        Some(50.0)
    );
    let json = inspected(&ui);
    assert_eq!(json[1]["kind"], "combined");
    assert_eq!(json[1]["components"][1]["mode"], "intersect");
    assert_eq!(json[1]["components"][1]["low"], 40.0);
    assert_eq!(json[1]["components"][3]["strokes"][0]["points"], 1);
    // Only the combined mask has an edit: it renders, with its parts.
    {
        let edits = ui.editor.edits.borrow();
        let parameters = edits.edit_parameters().expect("edits");
        assert_eq!(parameters.masks.len(), 1);
        assert_eq!(parameters.masks.as_slice()[0].parts.len(), 3);
    }

    // The cap, and deleting: the first goes, the next starts the mask.
    run(
        "develop.mask.component.add",
        serde_json::json!({ "kind": "radial", "centre_x": 0.3 }),
    )
    .expect("a radial adds");
    assert_eq!(mask(&ui, 1).components[3].mode, MaskMode::Add);
    assert!(
        run(
            "develop.mask.component.add",
            serde_json::json!({ "kind": "radial" })
        )
        .is_err(),
        "five components at most"
    );
    run(
        "develop.mask.component.remove",
        serde_json::json!({ "component": 0 }),
    )
    .expect("remove the first");
    assert_eq!(undo_label(&ui), "Delete Mask Component");
    assert_eq!(mask(&ui, 1).shape.kind(), "luminance");
    assert_eq!(mask(&ui, 1).component_count(), 4);
    ui.editor.undo();
    ui.editor.undo();
    assert_eq!(mask(&ui, 1).component_count(), 4);
    assert_eq!(mask(&ui, 1).shape.kind(), "linear");
    assert!(
        run(
            "develop.mask.component.remove",
            serde_json::json!({ "index": 0, "component": 0 })
        )
        .is_err(),
        "a mask keeps its last component"
    );
    // A pick needs an open photo's pixels (the harness has none).
    let steps = ui.steps().0;
    assert!(
        run(
            "develop.mask.pick",
            serde_json::json!({ "index": 1, "x": 0.5, "y": 0.5 })
        )
        .is_err()
    );
    assert!(
        run(
            "develop.mask.pick",
            serde_json::json!({ "index": 0, "x": 0.5, "y": 0.5 })
        )
        .is_err(),
        "a luminance mask has no colour"
    );
    assert_eq!(ui.steps().0, steps);

    // The panel: the Components list and the selected one's sliders.
    run("develop.mask.toggle", serde_json::json!({})).expect("open");
    run(
        "develop.mask.select",
        serde_json::json!({ "index": 1, "component": 2 }),
    )
    .expect("select the colour range");
    ui.render();
    let app = ui.app.clone_strong();
    let state = app.global::<MaskState>();
    assert_eq!(state.get_component(), 2);
    assert_eq!(state.get_shape_heading(), "COLOUR RANGE");
    assert!(state.get_pickable());
    assert_eq!(state.get_components().row_count(), 4);
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    const PANEL: [&str; 12] = [
        "mask.section.components",
        "mask.component.add",
        "mask.components",
        "mask.component.0",
        "mask.component.3",
        "mask.component.mode.1",
        "mask.section.shape",
        "mask.pick",
        "slider.mask.hue",
        "slider.mask.colour_saturation",
        "slider.mask.range",
        "slider.mask.feather",
    ];
    // On a 13" MacBook a combined mask's controls, up to the selected
    // colour range's last slider, show above the pinned footer.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    let (_, footer_top, ..) = rect(&ui, "mask.cancel");
    for id in PANEL {
        let (_, top, _, height) = rect(&ui, id);
        assert!(
            top + height <= footer_top,
            "{id} ends at {} below the footer at {footer_top}",
            top + height
        );
    }
    let (_, top, _, height) = rect(&ui, "mask.done");
    assert!(top + height <= 891.0, "Done ends at {}", top + height);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();
    let tool = ui.editor.inspect_mask_tool().expect("the tool");
    assert_eq!(tool["component"], 2);
    assert!(
        tool["on_screen"][1]["pin"].is_array(),
        "the gradient's handles show while a range is selected: {tool}"
    );
    assert!(tool["on_screen"][0]["pin"].is_null(), "a range has no pin");
    // The tint shows the combined mask.
    run("develop.mask.overlay", serde_json::json!({})).expect("overlay");
    let overlay = ui.editor.develop.mask_overlay().expect("the tint");
    assert_eq!(overlay.parts.len(), 3);
    ui.snapshot("mask-panel-3-components");
    run("develop.mask.overlay", serde_json::json!({})).expect("overlay off");

    // A click selects a component; its mode turns.
    let click = |ui: &mut Harness, id: &str| {
        let at = widgets::find(&ui.app, id).expect(id).point(0.5, 0.5);
        ui.click(at.x, at.y);
        ui.render();
    };
    click(&mut ui, "mask.component.1");
    assert_eq!(state.get_component(), 1);
    assert_eq!(state.get_shape_heading(), "LUMINANCE RANGE");
    assert!(shown(&ui, "slider.mask.low") && !shown(&ui, "mask.pick"));
    click(&mut ui, "mask.component.mode.1");
    assert_eq!(mask(&ui, 1).components[0].mode, MaskMode::Add);
    assert_eq!(undo_label(&ui), "Component Mode");
    // Pick arms and disarms.
    click(&mut ui, "mask.component.2");
    click(&mut ui, "mask.pick");
    assert!(state.get_picking());
    assert_eq!(
        ui.editor.inspect_mask_tool().expect("tool")["picking"],
        true
    );
    run("develop.mask.pick", serde_json::json!({ "armed": false })).expect("disarm");
    assert!(!state.get_picking());
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(mask_checks;
    mask_tool_draws_moves_edits_and_cancels,
    mask_panel_replaces_the_develop_panel_and_fits_a_13_inch_screen,
    mask_sliders_follow_the_pointer_through_a_drag_like_develop_sliders,
    mask_commands_make_one_step_each_and_reach_the_render,
    brush_commands_paint_erase_and_set_the_brush,
    range_masks_and_components_by_command_and_in_the_panel,
);
