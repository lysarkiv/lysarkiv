use super::*;

/// The Lens panel's "Profile corrections" checkbox and its Photo
/// menu item (#92) follow the photo, toggle in one undo step, and are
/// disabled, with the reason as their hint, while the photo opens, where
/// its file has no profile, and under an older process until it updates.
/// A file with only a chromatic aberration profile (#167) can use it too.
pub(super) fn lens_profile_checkbox_follows_the_photo_and_explains_when_disabled() {
    use crate::control::widgets;
    use catalog_sqlite::EditCatalog;
    use develop_settings::{EditDocument, EditHistory, ProcessVersion};
    use i_slint_core::window::WindowInner;
    const CHECKBOX: &str = "develop.lens.profile";
    let workspace = std::env::temp_dir().join(format!("desktop-lens-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let source = workspace.join("photo.raf");
    let older = workspace.join("older.raf");
    for path in [&source, &older] {
        std::fs::write(path, b"raw").expect("source");
    }
    {
        // `older` was edited under process 6.
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        let photo = edits.photo_for_source(&older).expect("photo");
        let document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V6,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        );
        edits.save(&photo, &document).expect("save");
    }
    let lens = image_domain::LensDistortion::new(IMAGE, [-0.04, 0.0, 0.006]).expect("barrel");
    let mut ui = Harness::new(&catalog, &source);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let state = app.global::<LensState>();
    let photo = |lens| develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens,
        dynamic_range: None,
        chromatic: false,
    };
    let inspect = |ui: &Harness| crate::control::lens_report(&ui.editor);
    let menu = |ui: &mut Harness| {
        let (at, checked) = menu_item(ui, "Photo", "Lens Profile Corrections");
        WindowInner::from_pub(ui.app.window()).close_all_popups();
        ui.render();
        (at, checked)
    };
    let follows = |ui: &mut Harness, on: bool, how: &str| {
        ui.render();
        assert_eq!(
            ui.editor.edits.borrow().profile_corrections(),
            on,
            "{how}: the photo"
        );
        assert_eq!(widget_checked(ui, CHECKBOX), on, "{how}: the checkbox");
        assert_eq!(menu(ui).1, on, "{how}: the menu item");
        let lens = inspect(ui);
        assert_eq!(lens["enabled"], on, "{how}: {lens}");
        assert_eq!(lens["applied"], on, "{how}: {lens}");
        assert_eq!(
            ui.editor
                .develop
                .framing()
                .expect("framing")
                .lens()
                .is_some(),
            on,
            "{how}: the framing"
        );
    };
    let disabled = |ui: &mut Harness, reason: &str, how: &str| {
        ui.render();
        assert!(!state.get_available(), "{how}");
        let checkbox = widgets::find(&ui.app, CHECKBOX)
            .expect("checkbox")
            .to_json();
        assert_eq!(checkbox["enabled"], false, "{how}: {checkbox}");
        assert!(
            checkbox["description"]
                .as_str()
                .is_some_and(|text| text.contains(reason)),
            "{how}: {checkbox}"
        );
        assert!(!commands.is_enabled(CHECKBOX), "{how}");
        assert_eq!(inspect(ui)["available"], false, "{how}");
        assert!(
            inspect(ui)["reason"]
                .as_str()
                .is_some_and(|text| text.contains(reason)),
            "{how}"
        );
    };

    // Where the panel's rows end, measured before scrolling (as the black
    // & white row is).
    ui.render();
    let (x, _, width, _) = widgets::find(&ui.app, "develop.white_balance.pick")
        .expect("pick")
        .rect();
    let panel_right = x + width;
    // Lens starts collapsed (#204); open, the box is its first row.
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.render();
    assert!(widgets::find(&ui.app, CHECKBOX).is_err(), "collapsed");
    commands
        .execute(
            "develop.section",
            &serde_json::json!({ "section": "lens", "expanded": true }),
        )
        .expect("open Lens");
    // Headless, the photo never opens: the box waits for it.
    let checkbox = scroll_panel_to(&mut ui, CHECKBOX).to_json();
    assert_eq!(
        (&checkbox["role"], &checkbox["label"]),
        (&"checkbox".into(), &"Profile corrections".into()),
        "{checkbox}"
    );
    disabled(&mut ui, "still opening", "while opening");
    assert_eq!(inspect(&ui)["has_profile"], serde_json::Value::Null);
    // Its own row beneath the Lens heading (#204), nothing beside the
    // heading, inside the panel: it ends where the rows do.
    let right = |ui: &Harness, id: &str| {
        let (x, _, width, _) = widgets::find(&ui.app, id).expect(id).rect();
        x + width
    };
    let (_, heading_top, _, heading_height) = widgets::find(&ui.app, "develop.section.lens")
        .expect("heading")
        .rect();
    let (_, top, _, height) = widgets::find(&ui.app, CHECKBOX).expect("checkbox").rect();
    assert_eq!(
        (top, height),
        (
            heading_top + heading_height,
            ui.app
                .global::<crate::DevelopMetrics>()
                .get_group_heading_height()
        ),
        "a sub-heading's height under the heading"
    );
    assert!(
        right(&ui, CHECKBOX) <= panel_right + 0.5,
        "{:?} ends past the panel's {panel_right}",
        widgets::find(&ui.app, CHECKBOX).expect("checkbox").rect()
    );

    // A file with a profile, new under process 7: on.
    ui.editor.develop.set_test_photo(photo(Some(lens)));
    ui.editor.sync_ui(&app);
    assert!(state.get_available());
    assert_eq!(inspect(&ui)["has_profile"], true);
    assert!((inspect(&ui)["corner_percent"].as_f64().unwrap() + 3.4).abs() < 1e-9);
    follows(&mut ui, true, "at first");
    ui.snapshot("lens-1-on");

    click_widget(&mut ui, CHECKBOX);
    follows(&mut ui, false, "clicking the checkbox");
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(ui.app.get_undo_label(), "Undo Profile Corrections");
    assert_eq!(inspect(&ui)["corner_percent"], serde_json::Value::Null);
    ui.snapshot("lens-2-off");

    let (at, _) = menu_item(&mut ui, "Photo", "Lens Profile Corrections");
    ui.click(at.x, at.y);
    follows(&mut ui, true, "the menu item");
    assert_eq!(ui.steps(), (2, 2));
    ui.shortcut(&[Key::Control], 'z');
    follows(&mut ui, false, "undo");
    commands
        .execute(CHECKBOX, &serde_json::json!({ "enabled": true }))
        .expect("on");
    follows(&mut ui, true, "the command");
    // Without `enabled` it toggles.
    commands
        .execute(CHECKBOX, &serde_json::Value::Null)
        .expect("toggle");
    follows(&mut ui, false, "the command toggling");

    // A file without a profile (a PEF, an older RAF): disabled, unchecked
    // is not forced, and the manual slider still works.
    ui.editor.develop.set_test_photo(photo(None));
    ui.editor.sync_ui(&app);
    disabled(&mut ui, "no lens profile", "without a profile");
    assert_eq!(inspect(&ui)["has_profile"], false);
    assert_eq!(inspect(&ui)["applied"], false);
    assert!(
        commands
            .execute(CHECKBOX, &serde_json::json!({ "enabled": true }))
            .is_err()
    );

    // Edited under process 6: disabled until the photo updates.
    ui.open(&older);
    ui.editor.develop.set_test_photo(photo(Some(lens)));
    ui.editor.sync_ui(&app);
    scroll_panel_to(&mut ui, CHECKBOX);
    disabled(&mut ui, "need process 7", "under process 6");
    assert_eq!(inspect(&ui)["applied"], false);
    assert!(
        ui.editor
            .develop
            .framing()
            .expect("framing")
            .lens()
            .is_none()
    );
    // As Photo ▸ Update to Current Process does in Develop.
    let change = ui.editor.edits.borrow_mut().update_process();
    ui.editor.apply(Ok(change));
    ui.editor.sync_ui(&app);
    assert!(state.get_available());
    follows(&mut ui, true, "after updating the process");
    assert_eq!(inspect(&ui)["chromatic"]["has_profile"], false);
    assert_eq!(inspect(&ui)["chromatic"]["applied"], false);

    // A file with only a lateral chromatic aberration profile (an XF10
    // RAF, #167): available from process 12, where it corrects the colour
    // fringes and no distortion.
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        chromatic: true,
        ..photo(None)
    });
    ui.editor.sync_ui(&app);
    ui.render();
    assert!(state.get_available(), "{}", inspect(&ui));
    let lens = inspect(&ui);
    assert_eq!(lens["has_profile"], false, "{lens}");
    assert_eq!(lens["applied"], false, "{lens}");
    assert_eq!(lens["chromatic"]["has_profile"], true, "{lens}");
    assert_eq!(lens["chromatic"]["applied"], true, "{lens}");
    click_widget(&mut ui, CHECKBOX);
    ui.render();
    assert!(!ui.editor.edits.borrow().profile_corrections());
    assert_eq!(inspect(&ui)["chromatic"]["applied"], false);

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Light heading's as-shot dynamic range note (#174): a read-only
/// "DR 200 %: +1 EV" on photos the camera exposed darker, inside the
/// heading's row (no row of its own, collapsed or not), with its meaning
/// as the accessible description. Under an older process it says the
/// photo needs process 8 until it updates. The baseline belongs to each
/// photo's file: pasted Exposure stays relative, and a DR 100 % photo
/// shows no note and gets no baseline.
pub(super) fn dynamic_range_note_follows_the_photo_and_its_process() {
    use crate::control::widgets;
    use catalog_sqlite::EditCatalog;
    use develop_settings::{EditDocument, EditHistory, ProcessVersion, Section, SettingsTransfer};
    use raw_loader::{AsShotDynamicRange, DynamicRangeMode};
    const NOTE: &str = "develop.light.dynamic_range";
    let workspace = std::env::temp_dir().join(format!(
        "desktop-dynamic-range-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let source = workspace.join("dr200.raf");
    let plain = workspace.join("dr100.raf");
    let older = workspace.join("older.raf");
    for path in [&source, &plain, &older] {
        std::fs::write(path, b"raw").expect("source");
    }
    {
        // `older` was edited under process 7.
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
    let dr = |mode, development, auto| AsShotDynamicRange {
        mode,
        development: Some(development),
        auto,
    };
    let dr200 = dr(DynamicRangeMode::Auto, 100, Some(200));
    let dr100 = dr(DynamicRangeMode::Manual, 100, None);
    let dr400 = dr(DynamicRangeMode::Manual, 400, None);
    let photo = |dynamic_range| develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range,
        chromatic: false,
    };
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let state = app.global::<DynamicRangeState>();
    let inspect = |ui: &Harness| crate::control::dynamic_range_report(&ui.editor);
    let shown = |ui: &mut Harness, text: &str, how: &str| {
        ui.render();
        assert!(state.get_shown(), "{how}");
        let note = widgets::find(&ui.app, NOTE)
            .unwrap_or_else(|error| panic!("{how}: {error}"))
            .to_json();
        assert_eq!(
            (&note["role"], &note["label"]),
            (&"text".into(), &text.into()),
            "{how}: {note}"
        );
        assert!(
            note["description"]
                .as_str()
                .is_some_and(|text| text.contains("darker to keep its highlights")),
            "{how}: {note}"
        );
        assert_eq!(inspect(ui)["note"], text, "{how}");
    };
    let hidden = |ui: &mut Harness, how: &str| {
        ui.render();
        assert!(!state.get_shown(), "{how}");
        assert!(widgets::find(&ui.app, NOTE).is_err(), "{how}");
        assert_eq!(inspect(ui)["note"], serde_json::Value::Null, "{how}");
        assert_eq!(inspect(ui)["applied"], false, "{how}");
        assert_eq!(inspect(ui)["applied_ev"], 0.0, "{how}");
    };

    // Where the panel's rows end, measured before scrolling.
    ui.render();
    let (x, _, width, _) = widgets::find(&ui.app, "develop.white_balance.pick")
        .expect("pick")
        .rect();
    let panel_right = x + width;
    // Headless, the photo never opens: nothing to note yet.
    hidden(&mut ui, "while opening");
    assert_eq!(inspect(&ui)["setting"], serde_json::Value::Null);

    // DR Auto chose 200 %, new under process 8: +1 EV, applied.
    ui.editor.develop.set_test_photo(photo(Some(dr200)));
    ui.editor.sync_ui(&app);
    assert_eq!(
        ui.editor.edits.borrow().process_version(),
        ProcessVersion::LATEST
    );
    shown(&mut ui, "DR Auto 200 %: +1 EV", "DR Auto 200 %");
    let report = inspect(&ui);
    assert_eq!(report["setting"], "auto", "{report}");
    assert_eq!(report["development_percent"], 100, "{report}");
    assert_eq!(report["auto_percent"], 200, "{report}");
    assert_eq!(report["percent"], 200, "{report}");
    assert_eq!(report["baseline_ev"], 1.0, "{report}");
    assert_eq!(report["applied"], true, "{report}");
    assert_eq!(report["applied_ev"], 1.0, "{report}");
    // In the Light heading's row, inside the panel: no row of its own.
    let heading = widgets::find(&ui.app, "develop.section.light")
        .expect("heading")
        .rect();
    let note = widgets::find(&ui.app, NOTE).expect("note").rect();
    assert_eq!(
        (note.1, note.3),
        (heading.1, heading.3),
        "{note:?} {heading:?}"
    );
    assert!(note.0 >= heading.0 + heading.2, "{note:?} {heading:?}");
    assert!(
        note.0 + note.2 <= panel_right + 0.5,
        "{note:?} ends past the panel's {panel_right}"
    );
    let exposure = widgets::find(&ui.app, "slider.light.exposure")
        .expect("exposure")
        .rect();
    assert!(exposure.1 >= heading.1 + heading.3, "the rows stay put");
    // The Exposure slider still starts, and resets, at 0: the baseline
    // is the file's, not an adjustment.
    assert_eq!(ui.exposure(), 0.0);
    // Hovering shows what it means, above the row, inside the panel.
    const HINT: &str = "develop.light.dynamic_range_hint";
    assert!(widgets::find(&ui.app, HINT).is_err());
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(note.0 + note.2 / 2.0, note.1 + note.3 / 2.0),
    });
    ui.wait(600);
    ui.render();
    let hint = widgets::find(&ui.app, HINT).expect("hint");
    assert!(
        hint.label
            .as_deref()
            .is_some_and(|text| text.contains("1 stop darker")),
        "{}",
        hint.to_json()
    );
    let (hint_x, hint_y, hint_width, hint_height) = hint.rect();
    assert!(hint_y + hint_height <= note.1, "above the note");
    assert!(hint_x >= heading.0 - 0.5 && hint_x + hint_width <= panel_right + 0.5);
    let unlabelled = widgets::unlabelled(&ui.app);
    assert!(unlabelled.is_empty(), "{unlabelled:#?}");
    ui.snapshot("dynamic-range-1-dr200");
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(4.0, 4.0),
    });
    ui.render();
    assert!(widgets::find(&ui.app, HINT).is_err());
    // Both themes draw it from their palette.
    commands
        .execute("appearance.theme", &serde_json::json!({ "name": "warm" }))
        .expect("theme");
    shown(&mut ui, "DR Auto 200 %: +1 EV", "Warm");
    ui.snapshot("dynamic-range-2-warm");
    commands
        .execute(
            "appearance.theme",
            &serde_json::json!({ "name": "graphite" }),
        )
        .expect("theme");
    // Collapsed, the heading still notes it.
    commands
        .execute(
            "develop.section",
            &serde_json::json!({ "section": "light" }),
        )
        .expect("collapse");
    shown(&mut ui, "DR Auto 200 %: +1 EV", "collapsed");
    assert!(widgets::find(&ui.app, "slider.light.exposure").is_err());
    ui.snapshot("dynamic-range-3-collapsed");
    commands
        .execute(
            "develop.section",
            &serde_json::json!({ "section": "light" }),
        )
        .expect("expand");

    // +0.5 EV on top of the baseline, copied to a DR 100 % photo: the
    // paste carries the 0.5, never the baseline, and no note shows.
    let exposure = ControlId::EXPOSURE.as_str();
    app.invoke_control_changed(exposure.into(), 0.5);
    app.invoke_control_released(exposure.into());
    let copied = SettingsTransfer::new(
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .clone(),
        Section::ALL,
    );
    ui.open(&plain);
    ui.editor.develop.set_test_photo(photo(Some(dr100)));
    ui.editor.sync_ui(&app);
    hidden(&mut ui, "DR 100 %");
    assert_eq!(inspect(&ui)["percent"], 100);
    assert_eq!(inspect(&ui)["baseline_ev"], 0.0);
    let change = ui
        .editor
        .edits
        .borrow_mut()
        .paste(&copied, "Paste Settings");
    ui.editor.apply(Ok(change));
    assert_eq!(ui.exposure(), 0.5);
    hidden(&mut ui, "DR 100 % after the paste");

    // And back: a DR 400 % photo gets its own +2 EV under the same paste.
    ui.open(&source);
    ui.editor.develop.set_test_photo(photo(Some(dr400)));
    ui.editor.sync_ui(&app);
    let change = ui
        .editor
        .edits
        .borrow_mut()
        .paste(&copied, "Paste Settings");
    ui.editor.apply(Ok(change));
    assert_eq!(ui.exposure(), 0.5);
    shown(&mut ui, "DR 400 %: +2 EV", "DR 400 % after the paste");
    assert_eq!(inspect(&ui)["applied_ev"], 2.0);

    // Edited under process 7: the note says what it needs, and the
    // baseline waits until the photo updates.
    ui.open(&older);
    ui.editor.develop.set_test_photo(photo(Some(dr200)));
    ui.editor.sync_ui(&app);
    shown(&mut ui, "DR Auto 200 %: needs process 8", "under process 7");
    assert!(!state.get_applied());
    let report = inspect(&ui);
    assert_eq!(report["baseline_ev"], 1.0, "{report}");
    assert_eq!(report["applied"], false, "{report}");
    assert_eq!(report["applied_ev"], 0.0, "{report}");
    assert!(
        report["description"]
            .as_str()
            .is_some_and(|text| text.contains("Update to Current Process")),
        "{report}"
    );
    ui.snapshot("dynamic-range-4-needs-process");
    // As Photo ▸ Update to Current Process does in Develop.
    let change = ui.editor.edits.borrow_mut().update_process();
    ui.editor.apply(Ok(change));
    ui.editor.sync_ui(&app);
    shown(
        &mut ui,
        "DR Auto 200 %: +1 EV",
        "after updating the process",
    );
    assert!(state.get_applied());
    assert_eq!(inspect(&ui)["applied_ev"], 1.0);

    // A file without the tags (a PEF): nothing.
    ui.editor.develop.set_test_photo(photo(None));
    ui.editor.sync_ui(&app);
    hidden(&mut ui, "no dynamic range");
    assert_eq!(inspect(&ui)["setting"], serde_json::Value::Null);

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(lens_and_range_checks;
    lens_profile_checkbox_follows_the_photo_and_explains_when_disabled,
    dynamic_range_note_follows_the_photo_and_its_process,
);
