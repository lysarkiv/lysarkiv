use super::*;

pub(super) fn copy_paste_sync_before_after_and_grouped_undo() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-settings-check-{}", std::process::id()));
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
    settings_sync::install(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let sync = app.global::<SettingsSync>();
    let cull = app.global::<CullState>();
    let ids = grid_ids(&library);
    let stored = |index: usize| {
        catalog_sqlite::EditCatalog::open(&catalog)
            .expect("catalog")
            .load(&ids[index])
            .expect("load")
            .committed()
            .clone()
    };
    let exposure_of = |index: usize| stored(index).adjustments.light.exposure_ev;
    let turns_of = |index: usize| stored(index).adjustments.geometry.quarter_turns;
    let develop = |ui: &Harness| {
        // Never rendered on a GPU, so nothing opens: enable the controls.
        ui.app.set_controls_enabled(true);
        ui.app.set_loading(false);
        ui.app.invoke_focus_current();
    };
    // Thumbnails are framed like the photo (#87): photo 0 is landscape
    // until it is turned.
    let whole = wait_for_thumbnail(&mut ui, &library, 0, None);
    assert!(whole.0 > whole.1, "{whole:?}");
    let turned = (whole.1, whole.0);

    // Develop photo 0: +1.5 EV and a quarter turn.
    ui.press_key(Key::Home);
    ui.key('d');
    develop(&ui);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[0]));
    let exposure = ControlId::EXPOSURE.as_str();
    app.invoke_control_changed(exposure.into(), 1.5);
    app.invoke_control_released(exposure.into());
    app.global::<CropState>().invoke_rotate(true);
    assert_eq!((exposure_of(0), turns_of(0)), (1.5, 1));

    // \ shows the as-shot look and records nothing; an edit ends it.
    ui.key('\\');
    assert!(sync.get_showing_before());
    assert_eq!(ui.steps(), (2, 2));
    ui.render();
    ui.snapshot("settings-1-before");
    ui.key('\\');
    assert!(!sync.get_showing_before());
    ui.key('\\');
    app.invoke_control_changed(exposure.into(), 1.0);
    assert!(!sync.get_showing_before(), "editing shows the edit");
    app.invoke_control_changed(exposure.into(), 1.5);
    app.invoke_control_released(exposure.into());
    assert_eq!(ui.steps(), (2, 2), "the drag ended where it began");

    // Cmd-Shift-C: the checklist has every section, crop off; Return
    // copies.
    ui.shortcut(&[Key::Control, Key::Shift], 'c');
    assert!(sync.get_dialog_open());
    assert!(!sync.get_can_paste());
    let groups: Vec<_> = sync
        .get_groups()
        .iter()
        .map(|group| (group.id.to_string(), group.checked))
        .collect();
    assert_eq!(
        groups,
        develop_settings::Section::ALL
            .iter()
            .map(|section| (section.id().to_owned(), section.copied_by_default()))
            .collect::<Vec<_>>()
    );
    ui.render();
    ui.snapshot("settings-2-copy-dialog");
    ui.press_key(Key::Return);
    assert!(!sync.get_dialog_open());
    assert!(sync.get_can_paste());

    // In Develop, Cmd-Shift-V pastes onto the open photo only: one step of
    // its history, undone with Cmd-Z.
    ui.press_key(Key::RightArrow);
    develop(&ui);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    ui.shortcut(&[Key::Control, Key::Shift], 'v');
    assert_eq!(ui.exposure(), 1.5);
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(exposure_of(1), 1.5);
    assert_eq!(turns_of(1), 0, "crop & rotate was not copied");
    assert!(!cull.get_can_undo(), "not a Library step");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(exposure_of(1), 0.0);

    // In the Library, a paste onto the selection is one undo step; the
    // photo open in Develop reloads.
    let decoded = crate::edits::PhotoWhiteBalance {
        as_shot: image_domain::TemperatureTint {
            temperature_k: 4321.0,
            tint: 7.0,
        },
        auto: None,
    };
    ui.editor
        .edits
        .borrow_mut()
        .set_photo_white_balance(Some(decoded));
    ui.press_key(Key::Escape);
    assert!(app.global::<LibraryState>().get_active());
    wait_for_thumbnail(&mut ui, &library, 0, Some(turned));
    let (standin, developed) = library.borrow_mut().thumbnail(&ids[0]).expect("stand-in");
    assert_eq!(
        (standin.size().width, standin.size().height),
        turned,
        "Develop's stand-in is the framed thumbnail"
    );
    assert!(developed, "and shows the edit (#108)");
    ui.shortcut(&[Key::Control], 'a');
    assert_eq!(library.borrow().selection_ids().len(), 3);
    ui.shortcut(&[Key::Control, Key::Shift], 'v');
    assert_eq!((exposure_of(1), exposure_of(2)), (1.5, 1.5));
    assert_eq!(
        ui.editor.edits.borrow().photo_white_balance(),
        Some(decoded),
        "the reloaded photo keeps its decoded white balance"
    );
    assert_eq!(turns_of(0), 1, "photo 0 already matched and kept its turn");
    assert_eq!(cull.get_undo_label(), "Undo Paste Settings (2 Photos)");
    assert_eq!(ui.exposure(), 1.5, "the open photo reloaded");
    assert_eq!(ui.steps(), (1, 1));
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!((exposure_of(1), exposure_of(2)), (0.0, 0.0));
    assert_eq!(ui.exposure(), 0.0);
    assert_eq!(cull.get_redo_label(), "Redo Paste Settings (2 Photos)");
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    assert_eq!((exposure_of(1), exposure_of(2)), (1.5, 1.5));
    assert_eq!(ui.exposure(), 1.5);

    // Sync: the current photo (1) to the rest of the selection, with
    // Crop & Rotate opted in. Only photo 0 differs.
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    ui.shortcut(&[Key::Control, Key::Shift], 's');
    assert!(sync.get_dialog_open());
    assert_eq!(sync.get_confirm_label(), "Synchronize");
    let geometry = develop_settings::Section::ALL
        .iter()
        .position(|section| *section == develop_settings::Section::Geometry)
        .expect("geometry");
    sync.invoke_toggle_group(geometry as i32);
    ui.render();
    ui.snapshot("settings-3-sync-dialog");
    sync.invoke_confirm();
    assert!(!sync.get_dialog_open());
    assert_eq!((exposure_of(0), turns_of(0)), (1.5, 0));
    wait_for_thumbnail(&mut ui, &library, 0, Some(whole));
    assert_eq!(cull.get_undo_label(), "Undo Sync Settings");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(turns_of(0), 1);
    wait_for_thumbnail(&mut ui, &library, 0, Some(turned));
    // Photo 0's own history has the synced step to redo.
    let document = catalog_sqlite::EditCatalog::open(&catalog)
        .expect("catalog")
        .load(&ids[0])
        .expect("load");
    assert_eq!(document.history().redo_label(), Some("Sync Settings"));

    // Shift-Cmd-R resets every selected photo to a never-edited photo's
    // settings as one Library step (#118); undo restores them.
    let never_edited = develop_settings::DevelopSettings::default();
    let edited: Vec<_> = (0..3).map(stored).collect();
    assert!(edited.iter().all(|settings| *settings != never_edited));
    assert_eq!(library.borrow().selection_ids().len(), 3);
    ui.shortcut(&[Key::Control, Key::Shift], 'r');
    for index in 0..3 {
        assert_eq!(stored(index), never_edited, "photo {index}");
    }
    assert_eq!(cull.get_undo_label(), "Undo Reset All (3 Photos)");
    wait_for_thumbnail(&mut ui, &library, 0, Some(whole));
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!((0..3).map(stored).collect::<Vec<_>>(), edited);

    // In Develop it resets the open photo as one step of its history.
    ui.key('d');
    develop(&ui);
    let open = ui.editor.edits.borrow().photo_id().cloned().expect("open");
    let index = ids.iter().position(|id| *id == open).expect("in the grid");
    let (cursor, _) = ui.steps();
    let library_step = cull.get_undo_label();
    ui.shortcut(&[Key::Control, Key::Shift], 'r');
    assert_eq!(stored(index), never_edited);
    assert_eq!(ui.steps(), (cursor + 1, cursor + 1));
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Reset All"));
    assert_eq!(cull.get_undo_label(), library_step, "not a Library step");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(stored(index), edited[index]);
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    assert_eq!(stored(index), never_edited, "redo resets again");

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Photo ▸ Reset Geometry of Selection (#169) resets the framing of
/// every selected photo whose framing is not as shot as one Library step,
/// keeping their turns and every other setting; undo restores them.
pub(super) fn reset_geometry_of_the_library_selection_is_one_library_step() {
    use image_domain::{CropRect, Geometry};
    let fixtures = three_fixtures();
    let workspace = std::env::temp_dir().join(format!(
        "desktop-reset-geometry-library-check-{}",
        std::process::id()
    ));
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
    settings_sync::install(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let cull = app.global::<CullState>();
    let ids = grid_ids(&library);
    let stored = |index: usize| {
        catalog_sqlite::EditCatalog::open(&catalog)
            .expect("catalog")
            .load(&ids[index])
            .expect("load")
            .committed()
            .clone()
    };

    // Photos 0 and 1 are framed and turned; photo 2 only has exposure.
    {
        let mut edits = catalog_sqlite::EditCatalog::open(&catalog).expect("catalog");
        let exposure = develop_settings::control(ControlId::EXPOSURE.as_str()).expect("exposure");
        for (index, id) in ids.iter().enumerate() {
            let mut document = edits.load(id).expect("load");
            document.preview(exposure, 0.5).expect("exposure");
            document.commit_control(exposure);
            if index < 2 {
                document
                    .preview_geometry(Geometry {
                        crop: Some(CropRect::new(0.1, 0.1, 0.6, 0.6)),
                        straighten_degrees: -2.0,
                        quarter_turns: 1,
                        perspective_vertical: -15.0,
                        distortion: 10.0,
                        profile_corrections: false,
                        ..Geometry::default()
                    })
                    .expect("geometry");
                document.commit("Crop");
            }
            edits.save(id, &document).expect("save");
        }
    }
    let edited: Vec<_> = (0..3).map(stored).collect();
    ui.shortcut(&[Key::Control], 'a');
    assert_eq!(library.borrow().selection_ids().len(), 3);
    assert!(ui.editor.commands.is_enabled("develop.reset_geometry"));
    let (at, _) = menu_item(&mut ui, "Photo", "Reset Geometry of Selection");
    ui.click(at.x, at.y);
    ui.render();
    for (index, before) in edited.iter().enumerate() {
        let settings = stored(index);
        assert_eq!(
            settings.adjustments.geometry,
            Geometry {
                quarter_turns: before.adjustments.geometry.quarter_turns,
                ..Geometry::default()
            },
            "photo {index}"
        );
        assert_eq!(settings.adjustments.light, before.adjustments.light);
    }
    assert_eq!(stored(2), edited[2], "photo 2 was left alone");
    assert_eq!(
        cull.get_undo_label(),
        "Undo Reset Geometry (2 Photos)",
        "one Library step"
    );
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!((0..3).map(stored).collect::<Vec<_>>(), edited);
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    assert!(
        (0..2).all(|index| stored(index).adjustments.geometry.crop.is_none()),
        "redo resets again"
    );

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(settings_sync_checks;
    copy_paste_sync_before_after_and_grouped_undo,
    reset_geometry_of_the_library_selection_is_one_library_step,
);
