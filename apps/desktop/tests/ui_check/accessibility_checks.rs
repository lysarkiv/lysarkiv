use super::*;

/// Every interactive element has an accessible role and label (#104), on
/// every screen: the Library's empty state, grid and filter bar, Develop
/// with the filmstrip, the crop tool, compare, and the export and settings
/// dialogs. The stable widget ids the control channel documents are there,
/// and clicking a filter chip by id reaches it.
/// A photo that cannot be decoded says why in its banner (#109), and the
/// next photo starts without the old reason.
pub(super) fn an_unavailable_photo_says_why_in_the_banner() {
    use crate::control::widgets;
    let workspace =
        std::env::temp_dir().join(format!("desktop-banner-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let banner = |ui: &Harness| -> Vec<String> {
        widgets::list(&ui.app)
            .into_iter()
            .filter_map(|widget| widget.label)
            .filter(|label| label.starts_with("Unavailable"))
            .collect()
    };
    assert!(banner(&ui).is_empty(), "{:?}", banner(&ui));

    let fatal = RefCell::new(None);
    set_unavailable_because(
        &ui.app.as_weak(),
        &fatal,
        "RAW decode failed: Malformed: offset is behind EOF".to_owned(),
        "file truncated",
    );
    ui.render();
    assert_eq!(banner(&ui), ["Unavailable: file truncated"]);
    assert_eq!(
        ui.app.get_status_label().as_str(),
        "RAW decode failed: Malformed: offset is behind EOF",
        "the full error stays in the status for ui.inspect"
    );

    // Without a reason the banner stays as it was.
    set_unavailable(&ui.app.as_weak(), &fatal, "no GPU".to_owned());
    ui.render();
    assert_eq!(banner(&ui), ["Unavailable"]);

    set_unavailable_because(&ui.app.as_weak(), &fatal, "x".to_owned(), "file corrupt");
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    assert_eq!(ui.app.get_unavailable_reason().as_str(), "");
    ui.render();
    assert!(banner(&ui).is_empty(), "{:?}", banner(&ui));
    let _ = std::fs::remove_dir_all(&workspace);
}

pub(super) fn every_interactive_element_has_a_role_and_a_label() {
    require_raw_fixtures!(@three);
    use crate::control::widgets;
    use serde_json::Value;
    use slint::Model;

    fn check(ui: &mut Harness, screen: &str, expected: &[&str]) -> Vec<widgets::Widget> {
        ui.render();
        let problems = widgets::unlabelled(&ui.app);
        assert!(problems.is_empty(), "{screen}: {problems:#?}");
        let list = widgets::list(&ui.app);
        let ids: Vec<&str> = list.iter().map(|widget| widget.id.as_str()).collect();
        for id in expected {
            assert!(ids.contains(id), "{screen}: {id} missing from {ids:?}");
        }
        list
    }
    fn json_of(list: &[widgets::Widget], id: &str) -> Value {
        list.iter()
            .find(|widget| widget.id == id)
            .unwrap_or_else(|| panic!("no {id}"))
            .to_json()
    }
    fn click(ui: &mut Harness, id: &str) {
        let widget = widgets::find(&ui.app, id).expect("widget");
        for (delay, event) in widgets::click(widget.point(0.5, 0.5), PointerEventButton::Left) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
        }
        ui.render();
    }

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-labels-check-{}", std::process::id()));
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
    let _export = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();

    // The empty state: Import Photos….
    let list = check(&mut ui, "empty state", &["library.import"]);
    assert_eq!(json_of(&list, "library.import")["role"], "button");

    // The grid and the filter bar, with photo 0 picked, 3 stars and red.
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    ui.press_key(Key::Home);
    ui.key('p');
    ui.key('3');
    ui.key('6');
    let list = check(
        &mut ui,
        "library",
        &[
            "grid",
            "grid.0",
            "grid.2",
            "filter.pick",
            "filter.unflagged",
            "filter.reject",
            "filter.rating.1",
            "filter.rating.3",
            "filter.rating.5",
            "filter.label.red",
            "filter.label.yellow",
            "filter.label.green",
            "filter.label.blue",
            "filter.unreviewed",
        ],
    );
    let tile = json_of(&list, "grid.0");
    assert_eq!(tile["role"], "listitem", "{tile}");
    assert_eq!(tile["description"], "Picked, 3 stars, Red label", "{tile}");
    let pick = json_of(&list, "filter.pick");
    assert_eq!(
        (&pick["role"], &pick["label"]),
        (&"button".into(), &"Picked".into())
    );
    assert_eq!(pick["checked"], false, "{pick}");
    assert_eq!(json_of(&list, "filter.rating.3")["label"], "3 stars");
    assert_eq!(json_of(&list, "filter.label.red")["label"], "Red label");
    // The chips work where the tree says they are.
    click(&mut ui, "filter.label.red");
    assert!(state.get_filter().red);
    click(&mut ui, "filter.rating.3");
    assert_eq!(state.get_filter().min_rating, 3);
    let list = check(&mut ui, "filtered library", &["filter.clear"]);
    assert_eq!(json_of(&list, "filter.rating.3")["checked"], true);
    assert_eq!(json_of(&list, "filter.label.red")["checked"], true);
    click(&mut ui, "filter.clear");
    assert!(!state.get_filter().active);

    // Develop, with the filmstrip, the zoom bar and the diagnostics panel.
    ui.press_key(Key::Home);
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.set_diagnostics_available(true);
    ui.app.set_diagnostics_visible(true);
    ui.app.global::<DevelopInput>().set_ready(true);
    ui.app.invoke_focus_current();
    let list = check(
        &mut ui,
        "develop",
        &[
            "develop.viewport",
            "button:Fit",
            "button:1:2",
            "button:100%",
            "slider.light.exposure",
            "reset.light.exposure",
            "develop.white_balance.mode",
            "develop.white_balance.pick",
            "develop.section.histogram",
            "develop.histogram.highlights",
            "develop.histogram.shadows",
            "diagnostics.toggle",
            "filmstrip",
            "filmstrip.0",
            "filmstrip.2",
        ],
    );
    // The histogram's clipping triangles (#144) toggle a side.
    let triangle = json_of(&list, "develop.histogram.highlights");
    assert_eq!(triangle["role"], "button", "{triangle}");
    assert_eq!(triangle["label"], "Highlight clipping", "{triangle}");
    assert_eq!(triangle["checked"], false, "{triangle}");
    let strip_tile = json_of(&list, "filmstrip.0");
    assert_eq!(strip_tile["role"], "listitem", "{strip_tile}");
    assert_eq!(strip_tile["label"], tile["label"], "{strip_tile}");
    assert_eq!(strip_tile["description"], "Picked, 3 stars, Red label");
    assert_eq!(
        json_of(&list, "develop.white_balance.mode")["label"],
        "White Balance"
    );
    assert_eq!(json_of(&list, "develop.viewport")["label"], "Photo");
    // Black & White (#130), below the fold: its mix sliders show while
    // the photo is black and white.
    scroll_panel_to(&mut ui, "develop.black_white.enabled");
    assert!(widgets::find(&ui.app, "slider.black_white.red").is_err());
    click(&mut ui, "develop.black_white.enabled");
    scroll_panel_to(&mut ui, "slider.black_white.magenta");
    let mix: Vec<_> = develop_settings::controls_in(develop_settings::Section::BlackWhite)
        .map(|spec| (spec.label, format!("slider.{}", spec.id.as_str())))
        .collect();
    assert_eq!(mix.len(), 8);
    let mut expected = vec![
        "develop.black_white.enabled",
        "develop.black_white.filter",
        "reset.black_white.red",
    ];
    expected.extend(mix.iter().map(|(_, id)| id.as_str()));
    let list = check(&mut ui, "develop, black & white", &expected);
    let toggle = json_of(&list, "develop.black_white.enabled");
    assert_eq!(
        (&toggle["role"], &toggle["label"], &toggle["checked"]),
        (&"switch".into(), &"Black & White".into(), &true.into()),
        "{toggle}"
    );
    assert_eq!(
        json_of(&list, "develop.black_white.filter")["label"],
        "Black & White Filter"
    );
    for (label, id) in &mix {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["role"], &slider["label"]),
            (&"slider".into(), &(*label).into()),
            "{slider}"
        );
        assert_eq!(
            (&slider["minimum"], &slider["maximum"]),
            (&(-100.0).into(), &100.0.into()),
            "{slider}"
        );
    }
    scroll_panel_to(&mut ui, "develop.black_white.enabled");
    click(&mut ui, "develop.black_white.enabled");
    // The LUTs section (#81, #437), collapsed until expanded; with a LUT,
    // its name, input menu and strength slider on top.
    let cube = workspace.join("Look.cube");
    std::fs::write(
        &cube,
        image_domain::Lut3d::from_fn(2, |rgb| rgb)
            .expect("identity")
            .to_cube(),
    )
    .expect("cube");
    ui.editor.set_data_root(Some(&workspace.join("user")));
    let lut_commands = Rc::clone(&ui.editor.commands);
    lut_commands
        .execute("develop.section", &serde_json::json!({ "section": "luts" }))
        .expect("expand");
    lut_commands
        .execute(
            "develop.lut.import",
            &serde_json::json!({ "path": cube.to_str().expect("utf-8") }),
        )
        .expect("import");
    scroll_panel_to(&mut ui, "slider.lut.strength");
    let list = check(
        &mut ui,
        "develop, LUT",
        &[
            "develop.section.luts",
            "develop.switch.lut",
            "develop.lut.name",
            "develop.lut.clear",
            "develop.lut.input",
            "slider.lut.strength",
            "reset.lut.strength",
        ],
    );
    for (id, role, label) in [
        ("develop.lut.clear", "button", "Clear LUT"),
        ("develop.lut.input", "combobox", "LUT Input"),
        ("slider.lut.strength", "slider", "Strength"),
    ] {
        let widget = json_of(&list, id);
        assert_eq!(
            (&widget["role"], &widget["label"]),
            (&role.into(), &label.into()),
            "{widget}"
        );
    }
    lut_commands
        .execute("develop.lut.set", &serde_json::json!({ "id": "none" }))
        .expect("none");
    lut_commands
        .execute(
            "develop.section",
            &serde_json::json!({ "section": "luts", "expanded": false }),
        )
        .expect("collapse");
    // Sharpening (#127), below the fold.
    scroll_panel_to(&mut ui, "slider.detail.sharpen_masking");
    let list = check(
        &mut ui,
        "develop, sharpening",
        &[
            "slider.detail.sharpen_amount",
            "reset.detail.sharpen_amount",
            "slider.detail.sharpen_radius",
            "reset.detail.sharpen_radius",
            "slider.detail.sharpen_detail",
            "reset.detail.sharpen_detail",
            "slider.detail.sharpen_masking",
            "reset.detail.sharpen_masking",
        ],
    );
    for (id, label, maximum, preview) in [
        ("slider.detail.sharpen_amount", "Amount", 150.0, "detail"),
        ("slider.detail.sharpen_radius", "Radius", 3.0, "detail"),
        ("slider.detail.sharpen_detail", "Detail", 100.0, "detail"),
        (
            "slider.detail.sharpen_masking",
            "Masking",
            100.0,
            "edge mask",
        ),
    ] {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["role"], &slider["label"], &slider["maximum"]),
            (&"slider".into(), &label.into(), &maximum.into()),
            "{slider}"
        );
        let description = slider["description"].as_str().unwrap_or_default();
        assert!(
            description.starts_with("Option-drag (⌥, Alt) to preview")
                && description.ends_with(preview),
            "{slider}"
        );
    }
    // Texture and Clarity (#128): Detail ▸ Presence, below Sharpening.
    scroll_panel_to(&mut ui, "slider.detail.clarity");
    let list = check(
        &mut ui,
        "develop, presence",
        &[
            "develop.section.presence",
            "slider.detail.texture",
            "reset.detail.texture",
            "slider.detail.clarity",
            "reset.detail.clarity",
        ],
    );
    let heading = json_of(&list, "develop.section.presence");
    assert_eq!(
        (&heading["role"], &heading["label"]),
        (&"button".into(), &"PRESENCE".into()),
        "{heading}"
    );
    for (id, label) in [
        ("slider.detail.texture", "Texture"),
        ("slider.detail.clarity", "Clarity"),
    ] {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["role"], &slider["label"]),
            (&"slider".into(), &label.into()),
            "{slider}"
        );
        assert_eq!(
            (&slider["minimum"], &slider["maximum"], &slider["value"]),
            (&(-100.0).into(), &100.0.into(), &0.0.into()),
            "{slider}"
        );
        assert_eq!(
            slider["description"], "Option-drag (⌥, Alt) to preview the detail",
            "{slider}"
        );
        let reset = json_of(&list, &id.replace("slider.", "reset."));
        assert_eq!(
            (&reset["role"], &reset["label"]),
            (&"button".into(), &format!("Reset {label}").into()),
            "{reset}"
        );
    }
    // Transform, Lens, Effects and Calibration start collapsed, so the
    // panel still fits a 13" screen with the Effects heading (#189) and
    // Lens's groups (#204), and so do the vignetting disclosures and the
    // Colour Mixer (#249) and Colour Grading (#267); `develop.section`
    // opens them.
    for id in [
        "transform",
        "lens",
        "effects",
        "color_grading",
        "calibration",
    ] {
        assert_eq!(
            json_of(&list, &format!("develop.section.{id}"))["expanded"],
            false,
            "{id}"
        );
    }
    for id in [
        "transform",
        "lens",
        "lens_vignetting",
        "effects",
        "effects_detail",
    ] {
        ui.app.global::<Commands>().invoke_run(
            "develop.section".into(),
            format!("{{\"section\":\"{id}\",\"expanded\":true}}").into(),
        );
    }
    // Perspective and distortion (#121), below the fold.
    scroll_panel_to(&mut ui, "slider.geometry.distortion");
    let list = check(
        &mut ui,
        "develop, scrolled",
        &[
            "slider.geometry.perspective_vertical",
            "reset.geometry.perspective_vertical",
            "slider.geometry.perspective_horizontal",
            "slider.geometry.distortion",
            "reset.geometry.distortion",
        ],
    );
    for (id, label) in [
        ("slider.geometry.perspective_vertical", "Vertical"),
        ("slider.geometry.perspective_horizontal", "Horizontal"),
        ("slider.geometry.distortion", "Distortion"),
    ] {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["role"], &slider["label"]),
            (&"slider".into(), &label.into()),
            "{slider}"
        );
        assert_eq!(
            (&slider["minimum"], &slider["maximum"]),
            (&(-100.0).into(), &100.0.into()),
            "{slider}"
        );
    }
    // Lens ▸ Vignetting Correction and Effects ▸ Post-Crop Vignette (#189,
    // #204): each under its group's sub-heading, which says what it does;
    // compact rows named for themselves, with full accessible labels; each
    // previews its falloff or mask only on an Option-drag (#197), and both
    // amounts reach ±200.
    // Two screens: sections B's headings (#264) leave them taller than the
    // check's window.
    scroll_panel_to(&mut ui, "slider.lens.vignetting");
    let mut list = check(
        &mut ui,
        "develop, vignetting correction",
        &[
            "develop.section.lens_vignetting",
            "slider.lens.vignetting",
            "slider.lens.vignetting_y",
        ],
    );
    scroll_panel_to(&mut ui, "slider.effects.vignette_highlights");
    list.extend(check(
        &mut ui,
        "develop, post-crop vignette",
        &[
            "develop.section.effects",
            "develop.group.effects.vignette",
            "develop.section.effects_detail",
            "slider.effects.vignette",
            "slider.effects.vignette_highlights",
        ],
    ));
    for (id, label, expanded) in [
        (
            "develop.section.lens_vignetting",
            "Vignetting Correction",
            true,
        ),
        ("develop.section.effects", "EFFECTS", true),
        ("develop.section.effects_detail", "Detail", true),
    ] {
        let toggle = json_of(&list, id);
        assert_eq!(
            (&toggle["role"], &toggle["label"], &toggle["expanded"]),
            (&"button".into(), &label.into(), &expanded.into()),
            "{toggle}"
        );
    }
    let group = json_of(&list, "develop.group.effects.vignette");
    assert_eq!(
        (&group["role"], &group["label"]),
        (&"text".into(), &"Post-Crop Vignette".into()),
        "{group}"
    );
    assert!(
        group["description"]
            .as_str()
            .is_some_and(|text| text.contains("cropped")),
        "{group}"
    );
    assert!(
        json_of(&list, "develop.section.lens_vignetting")["description"]
            .as_str()
            .is_some_and(|text| text.contains("uncropped")),
        "the correction says it covers the whole frame"
    );
    for (id, minimum, maximum) in [
        (
            "slider.lens.vignetting",
            image_domain::LensVignetting::AMOUNT_MIN,
            image_domain::LensVignetting::AMOUNT_MAX,
        ),
        (
            "slider.effects.vignette",
            image_domain::PostCropVignette::AMOUNT_MIN,
            image_domain::PostCropVignette::AMOUNT_MAX,
        ),
    ] {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["minimum"], &slider["maximum"]),
            (&f64::from(minimum).into(), &f64::from(maximum).into()),
            "{slider}"
        );
    }
    for (id, label, description) in [
        (
            "slider.lens.vignetting",
            "Vignetting Correction",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.lens.vignetting_midpoint",
            "Vignetting Correction Midpoint",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.lens.vignetting_hardness",
            "Vignetting Correction Hardness",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.lens.vignetting_roundness",
            "Vignetting Correction Roundness",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.lens.vignetting_x",
            "Vignetting Correction Centre X",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.lens.vignetting_y",
            "Vignetting Correction Centre Y",
            "Option-drag (⌥, Alt) to preview the falloff",
        ),
        (
            "slider.effects.vignette",
            "Post-Crop Vignette",
            "Option-drag (⌥, Alt) to preview the vignette's mask",
        ),
        (
            "slider.effects.vignette_midpoint",
            "Post-Crop Vignette Midpoint",
            "Option-drag (⌥, Alt) to preview the vignette's mask",
        ),
        (
            "slider.effects.vignette_roundness",
            "Post-Crop Vignette Roundness",
            "Option-drag (⌥, Alt) to preview the vignette's mask",
        ),
        (
            "slider.effects.vignette_feather",
            "Post-Crop Vignette Feather",
            "Option-drag (⌥, Alt) to preview the vignette's mask",
        ),
        (
            "slider.effects.vignette_highlights",
            "Post-Crop Vignette Highlights",
            "",
        ),
    ] {
        let slider = json_of(&list, id);
        assert_eq!(
            (&slider["role"], &slider["label"]),
            (&"slider".into(), &label.into()),
            "{slider}"
        );
        assert_eq!(
            slider["description"].as_str().unwrap_or(""),
            description,
            "{slider}"
        );
        let reset = json_of(&list, &id.replace("slider.", "reset."));
        assert_eq!(reset["label"], format!("Reset {label}"), "{reset}");
    }
    ui.app.set_diagnostics_visible(false);
    ui.app.set_diagnostics_available(false);

    // The crop tool, with a saved ratio. Nothing is decoded headless, so
    // the photo's size is given.
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let crop = app.global::<CropState>();
    ui.key('r');
    assert!(crop.get_active());
    assert!(crop.invoke_save_custom("12:5".into()));
    // The side panel is Crop & Straighten (#177): Crop, Transform and
    // Lens, the footer pinned; the tone sections are gone.
    let list = check(
        &mut ui,
        "crop",
        &[
            "crop.reset",
            "crop.reset_geometry",
            "crop.aspect",
            "crop.orientation",
            "crop.lock",
            "slider.crop.straighten",
            "reset.crop.straighten",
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
        ],
    );
    for gone in [
        "slider.light.exposure",
        "develop.section.histogram",
        "develop.section.light",
        "develop.undo",
        "develop.process",
        "crop.aspect.original",
        "crop.ratio",
        // Lens ▸ Vignetting Correction stays in Develop (#189, #204).
        "develop.section.lens_vignetting",
        "slider.lens.vignetting",
        "slider.lens.vignetting_midpoint",
        "slider.effects.vignette",
    ] {
        assert!(
            list.iter().all(|widget| widget.id != gone),
            "crop: {gone} shows"
        );
    }
    let straighten = json_of(&list, "slider.crop.straighten");
    assert_eq!(
        (&straighten["role"], &straighten["label"]),
        (&"slider".into(), &"Angle".into())
    );
    let aspect = json_of(&list, "crop.aspect");
    assert_eq!(
        (&aspect["role"], &aspect["label"], &aspect["value"]),
        (&"combobox".into(), &"Aspect".into(), &"12:5".into()),
        "{aspect}"
    );
    let lock = json_of(&list, "crop.lock");
    assert_eq!(
        (&lock["role"], &lock["checked"]),
        (&"button".into(), &true.into()),
        "{lock}"
    );
    assert_eq!(json_of(&list, "crop.overlay")["value"], "Thirds");
    assert_eq!(json_of(&list, "crop.done")["label"], "Done");
    // The aspect list opens over the panel, its choices labelled; a
    // click picks one and closes it.
    click(&mut ui, "crop.aspect");
    let list = check(
        &mut ui,
        "crop, aspect list",
        &[
            "crop.aspect.original",
            "crop.aspect.as_shot",
            "crop.aspect.1:1",
            "crop.aspect.free",
            "crop.aspect.12:5",
            "crop.aspect.12:5.remove",
            "crop.aspect.custom",
        ],
    );
    let saved = json_of(&list, "crop.aspect.12:5");
    assert_eq!(
        (&saved["role"], &saved["checked"]),
        (&"listitem".into(), &true.into()),
        "{saved}"
    );
    assert_eq!(json_of(&list, "crop.aspect.original")["checked"], false);
    assert_eq!(
        json_of(&list, "crop.aspect.12:5.remove")["label"],
        "Remove 12:5"
    );
    click(&mut ui, "crop.aspect.1:1");
    assert_eq!(crop.get_preset(), "1:1");
    assert!(widgets::find(&ui.app, "crop.aspect.1:1").is_err(), "closed");
    // Custom… opens the typed ratio field.
    click(&mut ui, "crop.aspect");
    click(&mut ui, "crop.aspect.custom");
    assert!(crop.get_custom_open());
    let list = check(&mut ui, "crop, custom", &["crop.ratio", "crop.save"]);
    assert_eq!(json_of(&list, "crop.ratio")["role"], "textinput");
    // The lock and the overlay, by their buttons and list.
    click(&mut ui, "crop.lock");
    assert!(!crop.get_locked());
    assert_eq!(crop.get_preset(), "Free");
    click(&mut ui, "crop.lock");
    assert!(crop.get_locked());
    assert_eq!(crop.get_preset(), "1:1", "the crop's own ratio locks");
    click(&mut ui, "crop.overlay");
    check(
        &mut ui,
        "crop, overlays",
        &["crop.overlay.grid", "crop.overlay.none"],
    );
    click(&mut ui, "crop.overlay.grid");
    assert_eq!(crop.get_overlay(), "grid");
    ui.press_key(Key::Escape);
    assert!(!crop.get_active());

    // The spot tool (#131): its modes are checkable, its sliders labelled.
    let spot = app.global::<SpotState>();
    ui.key('q');
    assert!(spot.get_active());
    let list = check(
        &mut ui,
        "spot",
        &[
            "spot.canvas",
            "spot.mode.heal",
            "spot.mode.clone",
            "slider.spot.size",
            "slider.spot.feather",
            "slider.spot.opacity",
            "spot.visualise",
            "slider.spot.threshold",
            "spot.delete",
            "spot.reset",
            "spot.cancel",
            "spot.done",
        ],
    );
    for (id, checked) in [
        ("spot.mode.heal", true),
        ("spot.mode.clone", false),
        ("spot.visualise", false),
    ] {
        let toggle = json_of(&list, id);
        assert_eq!(toggle["checked"], checked, "{toggle}");
    }
    assert_eq!(json_of(&list, "slider.spot.size")["label"], "Size");
    ui.press_key(Key::Escape);
    assert!(!spot.get_active());

    // Compare (a Library view, #106): both panes and the header's compare
    // buttons are labelled too.
    ui.key('c');
    assert!(app.global::<CompareState>().get_active());
    check(
        &mut ui,
        "compare",
        &[
            "mode.library",
            "mode.develop",
            "compare.select",
            "compare.candidate",
            "compare.swap",
            "compare.link",
            "compare.pick",
            "compare.develop",
            "compare.done",
        ],
    );
    // D opens the active side in Develop again.
    ui.key('d');
    assert!(!app.global::<CompareState>().get_active());
    assert!(!app.global::<LibraryState>().get_active());

    // The export dialog, and the strip of a running export.
    let export = app.global::<ExportState>();
    ui.shortcut(&[Key::Control, Key::Shift], 'E');
    assert!(export.get_dialog_open());
    check(
        &mut ui,
        "export dialog",
        &[
            "export.choose_folder",
            "export.size",
            "export.long_edge",
            "export.quality",
            "export.template",
            "export.policy",
            "export.close",
            "export.start",
        ],
    );
    ui.press_key(Key::Escape);
    assert!(!export.get_dialog_open());
    export.set_status_visible(true);
    export.set_running(true);
    check(
        &mut ui,
        "export status",
        &["export.cancel", "progressindicator:Export Progress"],
    );
    export.set_running(false);
    check(&mut ui, "export finished", &["export.dismiss"]);
    export.set_status_visible(false);

    // Copy Settings.
    let sync = app.global::<SettingsSync>();
    ui.shortcut(&[Key::Control, Key::Shift], 'c');
    assert!(sync.get_dialog_open());
    let group = format!(
        "settings.group.{}",
        sync.get_groups().row_data(0).expect("a group").id
    );
    let list = check(
        &mut ui,
        "copy settings",
        &[
            &group,
            "settings.all",
            "settings.none",
            "settings.cancel",
            "settings.confirm",
        ],
    );
    assert_eq!(json_of(&list, &group)["role"], "checkbox");
    ui.press_key(Key::Escape);
    assert!(!sync.get_dialog_open());

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(accessibility_checks;
    an_unavailable_photo_says_why_in_the_banner,
    every_interactive_element_has_a_role_and_a_label,
);
