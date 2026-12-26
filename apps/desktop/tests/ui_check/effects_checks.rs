use super::*;

/// Alt/Option-dragging a Sharpening slider shows its mask or detail in the
/// viewport until release (#127), through `view.detail_preview`, and still
/// records the drag as one step; a plain drag shows the photo. View ▸ Show
/// Sharpening Mask's check mark follows the mode however it was set.
pub(super) fn alt_dragging_a_sharpening_slider_previews_its_mask_or_detail() {
    use crate::develop::{ViewPreview, detail_preview_name};
    use i_slint_core::window::WindowInner;

    let workspace =
        std::env::temp_dir().join(format!("desktop-sharpen-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let mode = |ui: &Harness| detail_preview_name(ui.editor.develop.detail_preview());
    let global = |ui: &Harness| ui.app.global::<DetailPreview>().get_mode().to_string();
    // Drags `id` 40 px right, reporting the preview mid-drag.
    let drag = |ui: &mut Harness, id: &str, alt: bool| {
        let slider = scroll_panel_to(ui, id);
        let from = slider.point(0.5, 0.5);
        if alt {
            ui.dispatch(WindowEvent::KeyPressed {
                text: Key::Alt.into(),
            });
        }
        ui.press(from.x, from.y);
        let mut during = Vec::new();
        for step in 1..=4 {
            ui.wait(16);
            ui.dispatch(WindowEvent::PointerMoved {
                position: LogicalPosition::new(from.x + 10.0 * step as f32, from.y),
            });
            during.push(mode(ui));
        }
        ui.release(from.x + 40.0, from.y);
        if alt {
            ui.dispatch(WindowEvent::KeyReleased {
                text: Key::Alt.into(),
            });
        }
        ui.wait(1_000);
        ui.render();
        during
    };
    let steps = ui.steps().0;
    assert_eq!(
        drag(&mut ui, "slider.detail.sharpen_masking", true),
        ["mask"; 4]
    );
    assert_eq!(
        (mode(&ui), global(&ui).as_str()),
        ("off", "off"),
        "released"
    );
    assert_eq!(ui.steps().0, steps + 1, "an Alt-drag is still one step");
    let masking = ui
        .editor
        .edits
        .borrow()
        .document()
        .live()
        .adjustments
        .detail
        .sharpen_masking;
    assert!(masking > 0.0, "masking {masking}");
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    assert_eq!(
        drag(&mut ui, "slider.detail.sharpen_amount", true),
        ["detail"; 4]
    );
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::Shift.into(),
    });
    assert_eq!(
        drag(&mut ui, "slider.detail.sharpen_radius", false),
        ["off"; 4]
    );
    assert_eq!(
        drag(&mut ui, "slider.geometry.distortion", true),
        ["off"; 4]
    );
    assert_eq!(ui.steps().0, steps + 4);

    // The View menu's item and the command agree.
    const TITLE: &str = "Show Sharpening Mask";
    let checked = |ui: &mut Harness| {
        let (_, checked) = menu_item(ui, "View", TITLE);
        WindowInner::from_pub(ui.app.window()).close_all_popups();
        ui.render();
        checked
    };
    let choose = |ui: &mut Harness| {
        let (at, _) = menu_item(ui, "View", TITLE);
        ui.click(at.x, at.y);
        ui.render();
    };
    assert!(!checked(&mut ui));
    choose(&mut ui);
    assert_eq!(ui.editor.develop.detail_preview(), ViewPreview::Mask);
    assert!(checked(&mut ui));
    choose(&mut ui);
    assert_eq!(mode(&ui), "off");
    assert!(!checked(&mut ui));
    let run = |ui: &Harness, mode: &str| {
        let params = format!("{{\"mode\":\"{mode}\"}}");
        ui.app
            .global::<Commands>()
            .invoke_run("view.detail_preview".into(), params.into());
    };
    run(&ui, "detail");
    assert_eq!(mode(&ui), "detail");
    assert!(!checked(&mut ui), "the detail is not the mask");
    run(&ui, "mask");
    assert!(checked(&mut ui));
    // Opening a photo shows it, not the previous photo's mask.
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    assert_eq!((mode(&ui), global(&ui).as_str()), ("off", "off"));
    assert!(!checked(&mut ui));
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Lens ▸ Vignetting Correction and Effects ▸ Post-Crop Vignette (#189,
/// #204): their rows open from their disclosures; a drag renders the photo
/// with the new shape, and the falloff or mask shows only while Option/Alt
/// is held during it, pressed before or mid-drag (#197); `view.detail_preview`
/// and `develop.set` reach them, beyond 100 too; a collapsed Effects heading
/// names a changed vignette, a collapsed Lens heading and a closed
/// Vignetting Correction what is changed in them, and `ui.inspect` reports
/// the lens gain at the corners.
pub(super) fn vignetting_sliders_preview_their_falloff_and_effects_names_a_changed_vignette() {
    use crate::control::widgets;
    use crate::develop::detail_preview_name;

    let workspace =
        std::env::temp_dir().join(format!("desktop-vignetting-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let mode = |ui: &Harness| detail_preview_name(ui.editor.develop.detail_preview());
    let drag = |ui: &mut Harness, id: &str, alt: bool| {
        let slider = scroll_panel_to(ui, id);
        let from = slider.point(0.5, 0.5);
        if alt {
            ui.dispatch(WindowEvent::KeyPressed {
                text: Key::Alt.into(),
            });
        }
        ui.press(from.x, from.y);
        let mut during = Vec::new();
        for step in 1..=4 {
            ui.wait(16);
            ui.dispatch(WindowEvent::PointerMoved {
                position: LogicalPosition::new(from.x + 10.0 * step as f32, from.y),
            });
            during.push(mode(ui));
        }
        ui.release(from.x + 40.0, from.y);
        if alt {
            ui.dispatch(WindowEvent::KeyReleased {
                text: Key::Alt.into(),
            });
        }
        ui.wait(1_000);
        ui.render();
        during
    };
    let section = |id: &str, expanded: bool| {
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": id, "expanded": expanded }),
            )
            .expect(id);
    };
    ui.render();
    assert!(
        widgets::find(&ui.app, "slider.lens.vignetting").is_err(),
        "closed"
    );
    for id in ["lens", "lens_vignetting", "effects", "effects_detail"] {
        section(id, true);
    }
    let steps = ui.steps().0;
    assert_eq!(
        drag(&mut ui, "slider.lens.vignetting_midpoint", false),
        ["off"; 4]
    );
    assert_eq!(
        drag(&mut ui, "slider.lens.vignetting_midpoint", true),
        ["falloff"; 4]
    );
    assert_eq!(mode(&ui), "off", "released");
    assert_eq!(drag(&mut ui, "slider.lens.vignetting", false), ["off"; 4]);
    assert_eq!(
        drag(&mut ui, "slider.lens.vignetting", true),
        ["falloff"; 4]
    );
    assert_eq!(
        drag(&mut ui, "slider.effects.vignette_feather", false),
        ["off"; 4]
    );
    assert_eq!(
        drag(&mut ui, "slider.effects.vignette", true),
        ["vignette"; 4]
    );
    assert_eq!(
        drag(&mut ui, "slider.effects.vignette_highlights", true),
        ["off"; 4]
    );
    // Option pressed and let go mid-drag shows and hides the mask.
    let slider = scroll_panel_to(&mut ui, "slider.effects.vignette_roundness");
    let from = slider.point(0.5, 0.5);
    ui.press(from.x, from.y);
    let mut during = Vec::new();
    for step in 1..=6 {
        if step == 3 {
            ui.dispatch(WindowEvent::KeyPressed {
                text: Key::Alt.into(),
            });
        }
        if step == 5 {
            ui.dispatch(WindowEvent::KeyReleased {
                text: Key::Alt.into(),
            });
        }
        ui.wait(16);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(from.x + 8.0 * step as f32, from.y),
        });
        during.push(mode(&ui));
    }
    ui.release(from.x + 48.0, from.y);
    ui.wait(1_000);
    ui.render();
    assert_eq!(
        during,
        ["off", "off", "vignette", "vignette", "off", "off"],
        "Option mid-drag"
    );
    assert_eq!(mode(&ui), "off", "released");
    assert_eq!(ui.steps().0, steps + 8, "each drag is one step");
    let live = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .clone()
    };
    assert!(live(&ui).lens.vignetting > 0.0, "{:?}", live(&ui).lens);
    assert!(live(&ui).effects.vignette > 0.0, "{:?}", live(&ui).effects);
    let inspect = |ui: &Harness| crate::control::lens_report(&ui.editor)["vignetting"].clone();
    assert_eq!(inspect(&ui)["available"], true);
    let corner = inspect(&ui)["corner_ev"].as_f64().expect("corner");
    let expected = f64::from(live(&ui).lens.vignetting) / 50.0;
    assert!((corner - expected).abs() < 1e-6, "{corner} {expected}");

    commands
        .execute(
            "view.detail_preview",
            &serde_json::json!({ "mode": "falloff" }),
        )
        .expect("falloff");
    assert_eq!(mode(&ui), "falloff");
    commands
        .execute("view.detail_preview", &serde_json::json!({ "mode": "off" }))
        .expect("off");

    // Beyond 100 (#204): 150 is 3 EV at the corners. Closed, Vignetting
    // Correction names its amount; collapsed, Lens names it too.
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ "lens.vignetting": 150.0 }),
        )
        .expect("set");
    ui.render();
    assert_eq!(live(&ui).lens.vignetting, 150.0);
    let corner = inspect(&ui)["corner_ev"].as_f64().expect("corner");
    assert!((corner - 3.0).abs() < 1e-6, "{corner}");
    section("lens_vignetting", false);
    ui.render();
    assert!(widgets::find(&ui.app, "slider.lens.vignetting").is_err());
    let group = scroll_panel_to(&mut ui, "develop.section.lens_vignetting").to_json();
    assert_eq!(group["expanded"], false, "{group}");
    assert!(
        group["description"]
            .as_str()
            .is_some_and(|text| text.contains("(changed)")),
        "{group}"
    );
    section("lens", false);
    ui.render();
    let summary = widgets::find(&ui.app, "develop.lens.summary").expect("summary");
    assert_eq!(
        summary.to_json()["label"],
        "Vignetting +150",
        "{}",
        summary.to_json()
    );
    section("lens", true);
    section("lens_vignetting", true);

    // Collapsed, Effects names a changed vignette.
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ "effects.vignette": -30.0 }),
        )
        .expect("set");
    section("effects", false);
    ui.render();
    let summary = widgets::find(&ui.app, "develop.effects.summary").expect("summary");
    assert_eq!(
        summary.to_json()["label"],
        "Post-Crop Vignette -30",
        "{}",
        summary.to_json()
    );
    // The style (#197) is one step, shown in the summary and the menu.
    let steps = ui.steps().0;
    commands
        .execute(
            "develop.vignette_style",
            &serde_json::json!({ "style": "paint" }),
        )
        .expect("paint");
    ui.render();
    assert_eq!(ui.steps().0, steps + 1);
    assert_eq!(
        ui.editor.edits.borrow().vignette_style(),
        image_domain::VignetteStyle::Paint
    );
    assert_eq!(ui.app.global::<VignetteState>().get_style_index(), 1);
    let summary = widgets::find(&ui.app, "develop.effects.summary").expect("summary");
    assert_eq!(summary.to_json()["label"], "Post-Crop Vignette -30 (Paint)");
    assert!(
        commands
            .execute(
                "develop.vignette_style",
                &serde_json::json!({ "style": "overlay" }),
            )
            .is_err()
    );
    section("effects", true);
    ui.render();
    let style = scroll_panel_to(&mut ui, "develop.effects.vignette_style");
    assert_eq!(style.to_json()["value"], "Paint", "{}", style.to_json());
    commands
        .execute(
            "develop.vignette_style",
            &serde_json::json!({ "style": "exposure" }),
        )
        .expect("exposure");
    section("effects", false);
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ "effects.vignette": 0.0 }),
        )
        .expect("set");
    ui.render();
    assert!(widgets::find(&ui.app, "develop.effects.summary").is_err());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Lens ▸ Defringe (#173): its group's sub-heading opens six compact rows
/// named for themselves; `develop.defringe` sets them as one step (and
/// `reset` returns them to off); closed, the group and the collapsed Lens
/// heading name the amounts; `ui.inspect`'s lens report carries them.
pub(super) fn defringe_group_command_and_inspect_follow_the_photo() {
    use crate::control::widgets;

    let workspace =
        std::env::temp_dir().join(format!("desktop-defringe-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let section = |id: &str, expanded: bool| {
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": id, "expanded": expanded }),
            )
            .expect(id);
    };
    let inspect = |ui: &Harness| crate::control::lens_report(&ui.editor)["defringe"].clone();
    assert_eq!(inspect(&ui)["available"], true);
    assert_eq!(inspect(&ui)["applied"], false);
    assert_eq!(inspect(&ui)["purple"]["hue_min"], 250.0);

    section("lens", true);
    ui.render();
    let group = scroll_panel_to(&mut ui, "develop.section.lens_defringe").to_json();
    assert_eq!(
        (&group["role"], &group["label"], &group["expanded"]),
        (&"button".into(), &"Defringe".into(), &false.into()),
        "{group}"
    );
    assert!(widgets::find(&ui.app, "slider.lens.defringe_purple_amount").is_err());
    section("lens_defringe", true);
    ui.render();
    for id in [
        "slider.lens.defringe_purple_amount",
        "slider.lens.defringe_purple_hue_min",
        "slider.lens.defringe_purple_hue_max",
        "slider.lens.defringe_green_amount",
        "slider.lens.defringe_green_hue_min",
        "slider.lens.defringe_green_hue_max",
    ] {
        let slider = scroll_panel_to(&mut ui, id).to_json();
        assert_eq!(slider["role"], "slider", "{slider}");
    }
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");

    let steps = ui.steps().0;
    commands
        .execute(
            "develop.defringe",
            &serde_json::json!({ "purple": 6.0, "green": 3.0, "green_hue_max": 165.0 }),
        )
        .expect("defringe");
    ui.render();
    assert_eq!(ui.steps().0, steps + 1, "one step");
    let lens = ui
        .editor
        .edits
        .borrow()
        .document()
        .live()
        .adjustments
        .lens
        .clone();
    assert_eq!(
        (
            lens.defringe_purple_amount,
            lens.defringe_green_amount,
            lens.defringe_green_hue_max
        ),
        (6.0, 3.0, 165.0)
    );
    let report = inspect(&ui);
    assert_eq!(report["applied"], true, "{report}");
    assert_eq!(report["green"]["hue_max"], 165.0, "{report}");
    assert!(
        report["radius"].as_u64().is_some_and(|radius| radius >= 1),
        "{report}"
    );
    assert_eq!(report["summary"], "Purple 6, Green 3 (hue)", "{report}");
    let slider = scroll_panel_to(&mut ui, "slider.lens.defringe_purple_amount").to_json();
    assert_eq!(slider["value"], 6.0, "{slider}");
    assert!(
        commands
            .execute("develop.defringe", &serde_json::json!({}))
            .is_err(),
        "nothing to set"
    );

    section("lens_defringe", false);
    ui.render();
    let group = scroll_panel_to(&mut ui, "develop.section.lens_defringe").to_json();
    assert!(
        group["description"]
            .as_str()
            .is_some_and(|text| text.contains("(changed)")),
        "{group}"
    );
    section("lens", false);
    ui.render();
    let summary = widgets::find(&ui.app, "develop.lens.summary").expect("summary");
    assert_eq!(
        summary.to_json()["label"],
        "Defringe Purple 6, Green 3 (hue)",
        "{}",
        summary.to_json()
    );

    commands
        .execute("develop.defringe", &serde_json::json!({ "reset": true }))
        .expect("reset");
    ui.render();
    assert_eq!(inspect(&ui)["applied"], false);
    assert!(
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .lens
            .defringe()
            .is_default()
    );
    assert!(widgets::find(&ui.app, "develop.lens.summary").is_err());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Effects ▸ Grain (#265): its group's sub-heading, closed by default,
/// opens three compact rows named for themselves with full accessible
/// labels; closed, the group lights and names its Amount, and the
/// collapsed Effects heading names the grain beside the vignette.
pub(super) fn grain_group_opens_its_rows_and_the_effects_heading_names_it() {
    use crate::control::widgets;

    let workspace =
        std::env::temp_dir().join(format!("desktop-grain-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let section = |id: &str, expanded: bool| {
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": id, "expanded": expanded }),
            )
            .expect(id);
    };

    section("effects", true);
    ui.render();
    let group = scroll_panel_to(&mut ui, "develop.section.effects_grain").to_json();
    assert_eq!(
        (&group["role"], &group["label"], &group["expanded"]),
        (&"button".into(), &"Grain".into(), &false.into()),
        "{group}"
    );
    assert!(widgets::find(&ui.app, "slider.effects.grain_amount").is_err());
    section("effects_grain", true);
    ui.render();
    for (id, label) in [
        ("slider.effects.grain_amount", "Grain Amount"),
        ("slider.effects.grain_size", "Grain Size"),
        ("slider.effects.grain_roughness", "Grain Roughness"),
    ] {
        let slider = scroll_panel_to(&mut ui, id).to_json();
        assert_eq!(
            (&slider["role"], &slider["label"]),
            (&"slider".into(), &label.into()),
            "{slider}"
        );
        assert_eq!(
            (&slider["minimum"], &slider["maximum"]),
            (&0.0.into(), &100.0.into()),
            "{slider}"
        );
    }
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");

    let steps = ui.steps().0;
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ "effects.grain_amount": 35.0, "effects.grain_size": 60.0 }),
        )
        .expect("set");
    ui.render();
    assert_eq!(ui.steps().0, steps + 1, "one step");
    let grain = ui
        .editor
        .edits
        .borrow()
        .document()
        .live()
        .adjustments
        .effects
        .grain();
    assert_eq!(
        (grain.amount, grain.size, grain.roughness),
        (35.0, 60.0, 50.0)
    );
    section("effects_grain", false);
    ui.render();
    let group = scroll_panel_to(&mut ui, "develop.section.effects_grain").to_json();
    assert!(
        group["description"]
            .as_str()
            .is_some_and(|text| text.contains("(changed)")),
        "{group}"
    );
    section("effects", false);
    ui.render();
    let summary = widgets::find(&ui.app, "develop.effects.summary").expect("summary");
    assert_eq!(
        summary.to_json()["label"],
        "Grain 35",
        "{}",
        summary.to_json()
    );
    commands
        .execute(
            "develop.set",
            &serde_json::json!({ "effects.grain_amount": 0.0 }),
        )
        .expect("set");
    ui.render();
    assert!(widgets::find(&ui.app, "develop.effects.summary").is_err());
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Hovering a Sharpening slider for a moment shows what an Alt/Option-drag
/// previews (#143): the mask on Masking, the detail on the others, and
/// nothing on sliders without a preview. The hint hides while dragging and
/// when the pointer leaves, and the slider's accessible description says
/// the same.
pub(super) fn hovering_a_sharpening_slider_hints_at_its_preview() {
    use crate::control::widgets;

    let workspace =
        std::env::temp_dir().join(format!("desktop-preview-hint-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let hint = |ui: &mut Harness| {
        ui.render();
        widgets::find(&ui.app, "develop.preview_hint")
            .ok()
            .and_then(|hint| hint.label)
    };
    let hover = |ui: &mut Harness, at: LogicalPosition| {
        ui.dispatch(WindowEvent::PointerMoved { position: at });
        ui.render();
    };
    let suffix = |label: Option<String>| {
        label.map(|label| {
            assert!(
                label.starts_with("⌥-drag ") || label.starts_with("Alt-drag "),
                "{label}"
            );
            label.split_once("-drag ").expect("drag").1.to_owned()
        })
    };

    let masking = scroll_panel_to(&mut ui, "slider.detail.sharpen_masking");
    let at = masking.point(0.5, 0.5);
    hover(&mut ui, at);
    assert_eq!(hint(&mut ui), None, "not at once");
    ui.wait(500);
    let shown = hint(&mut ui);
    assert_eq!(suffix(shown).as_deref(), Some("to preview the mask"));
    let (_, hint_y, _, hint_height) = widgets::find(&ui.app, "develop.preview_hint")
        .expect("hint")
        .rect();
    assert!(
        hint_y + hint_height <= masking.rect().1,
        "the hint sits above the slider"
    );
    assert_eq!(
        masking.to_json()["description"],
        "Option-drag (⌥, Alt) to preview the edge mask"
    );
    ui.snapshot("preview-hint");
    // Pressing hides it; it does not change the preview without Alt.
    ui.press(at.x, at.y);
    assert_eq!(hint(&mut ui), None, "hidden while dragging");
    ui.release(at.x, at.y);
    ui.wait(1_000);

    let amount = widgets::find(&ui.app, "slider.detail.sharpen_amount").expect("amount");
    hover(&mut ui, amount.point(0.5, 0.5));
    ui.wait(500);
    assert_eq!(
        suffix(hint(&mut ui)).as_deref(),
        Some("to preview the detail")
    );
    assert_eq!(
        amount.to_json()["description"],
        "Option-drag (⌥, Alt) to preview the detail"
    );

    // Off the slider, and on one without a preview, there is none.
    hover(
        &mut ui,
        LogicalPosition::new(WIDTH as f32 / 3.0, HEIGHT as f32 / 2.0),
    );
    assert_eq!(hint(&mut ui), None, "gone when the pointer leaves");
    let distortion = scroll_panel_to(&mut ui, "slider.geometry.distortion");
    hover(&mut ui, distortion.point(0.5, 0.5));
    ui.wait(1_000);
    assert_eq!(hint(&mut ui), None, "Distortion previews nothing");
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(effects_checks;
    alt_dragging_a_sharpening_slider_previews_its_mask_or_detail,
    vignetting_sliders_preview_their_falloff_and_effects_names_a_changed_vignette,
    defringe_group_command_and_inspect_follow_the_photo,
    grain_group_opens_its_rows_and_the_effects_heading_names_it,
    hovering_a_sharpening_slider_hints_at_its_preview,
);
