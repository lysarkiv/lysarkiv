use super::*;

/// Update to Current Process (#140). Photos edited under process 2, as an
/// earlier version left them: in Develop, Sharpening is disabled and its
/// heading says why with an Update button; Update moves the photo to the
/// current process as one step, enabling Sharpening and keeping every
/// adjustment byte for byte; undo restores process 2 and redo the update.
/// The thumbnail is developed anew. In the Library, Photo ▸ Update to
/// Current Process updates the rest of the selection as one archive step,
/// undone and redone photo by photo.
pub(super) fn update_process_enables_sharpening_keeps_the_edits_and_undoes() {
    require_raw_fixtures!(@three);
    use crate::control::widgets;
    use catalog_sqlite::EditCatalog;
    use develop_settings::{EditDocument, EditHistory, ProcessVersion, control};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-process-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    // Every fixture edited (+0.5 EV, contrast +30) under process 2.
    let mut document = EditDocument::new(
        DevelopSettings {
            process_version: ProcessVersion::V2,
            ..DevelopSettings::default()
        },
        EditHistory::default(),
    );
    for (id, value) in [(ControlId::EXPOSURE, 0.5), (ControlId::CONTRAST, 30.0)] {
        let spec = control(id.as_str()).expect("control");
        document.preview(spec, value).expect("preview");
        assert!(document.commit_control(spec));
    }
    let seeded = document.committed().clone();
    {
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        for entry in std::fs::read_dir(&fixtures).expect("fixtures") {
            let path = entry.expect("entry").path();
            if raw_loader::formats::is_raw_path(&path) {
                let photo = edits.photo_for_source(&path).expect("photo");
                edits.save(&photo, &document).expect("save");
            }
        }
    }

    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    settings_sync::install(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let ids = grid_ids(&library);
    let stored = |index: usize| {
        EditCatalog::open(&catalog)
            .expect("catalog")
            .load(&ids[index])
            .expect("load")
    };
    for index in 0..3 {
        assert_eq!(stored(index).committed(), &seeded, "photo {index}");
    }
    wait_for(
        &mut ui,
        &library,
        "the process 2 thumbnails",
        |_, library| library.is_idle() && library.developed_count() == 3,
    );
    let process_2: Vec<_> = (0..3).map(|index| tile_pixels(&app, index)).collect();
    // The grid's current photo alone is selected.
    assert_eq!(app.global::<LibraryState>().get_selection_outdated(), 1);

    // Develop: Sharpening is disabled and its heading offers the update.
    ui.press_key(Key::Home);
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.invoke_focus_current();
    assert_eq!(app.get_process_version(), 2);
    let latest = i32::try_from(ProcessVersion::LATEST.number()).expect("process");
    assert_eq!(app.get_latest_process(), latest);
    let amount = scroll_panel_to(&mut ui, "slider.detail.sharpen_amount");
    assert_eq!(amount.to_json()["enabled"], false);
    let button = widgets::find(&ui.app, "develop.update_process")
        .expect("the Update button")
        .to_json();
    assert_eq!(
        (&button["role"], &button["label"], &button["enabled"]),
        (
            &"button".into(),
            &"Update to Current Process".into(),
            &true.into()
        ),
        "{button}"
    );
    // Presence (#128) needs process 6 too: it says so, but only the first
    // heading offers the button.
    let clarity = scroll_panel_to(&mut ui, "slider.detail.clarity");
    assert_eq!(clarity.to_json()["enabled"], false);
    let notes = widgets::list(&ui.app)
        .into_iter()
        .filter(|widget| widget.label.as_deref() == Some("Needs process 6"))
        .count();
    assert_eq!(notes, 2, "Sharpening and Presence say so");
    assert!(
        widgets::find(&ui.app, "develop.update_process#2").is_err(),
        "one Update button"
    );
    let process = widgets::find(&ui.app, "develop.process")
        .expect("the process label")
        .to_json();
    assert_eq!(
        process["label"],
        format!("Process 2 of {latest}"),
        "{process}"
    );
    let problems = widgets::unlabelled(&ui.app);
    assert!(problems.is_empty(), "{problems:#?}");
    assert!(commands.is_enabled("develop.update_process"));
    ui.snapshot("process-2");

    // Preview is read-only, even after both renders have arrived.
    let sync = app.global::<SettingsSync>();
    let preview_finished = |ui: &Harness, _: &LibraryController| {
        ui.wait(30);
        !sync.get_process_rendering()
    };
    click_widget(&mut ui, "develop.update_process");
    assert!(sync.get_dialog_open());
    wait_for(&mut ui, &library, "the process preview", preview_finished);
    assert!(sync.get_process_ready(), "{}", sync.get_dialog_note());
    let before = sync.get_preview_before().to_rgb8().expect("before pixels");
    let after = sync.get_preview_after().to_rgb8().expect("after pixels");
    assert!(before.as_bytes() != after.as_bytes(), "the look changes");
    let changes = widgets::find(&app, "settings.note").expect("change list");
    let changes = changes.label.expect("change text");
    assert!(changes.contains("Sharpening"), "{changes}");
    assert!(changes.contains("Noise Reduction"), "{changes}");
    assert_eq!(stored(0).committed(), &seeded);
    assert_eq!(stored(0).history().len(), 2);
    click_widget(&mut ui, "settings.cancel");
    assert!(!sync.get_dialog_open());
    assert_eq!(stored(0).committed(), &seeded);
    assert_eq!(stored(0).history().len(), 2);
    assert_eq!(app.get_process_version(), 2);

    // Update: the latest process, Sharpening enabled, the adjustments as stored.
    click_widget(&mut ui, "develop.update_process");
    wait_for(
        &mut ui,
        &library,
        "the reopened process preview",
        preview_finished,
    );
    assert!(sync.get_process_ready(), "{}", sync.get_dialog_note());
    click_widget(&mut ui, "settings.confirm");
    assert!(!sync.get_dialog_open());
    let updated = stored(0).committed().clone();
    assert_eq!(updated.process_version, ProcessVersion::LATEST);
    assert_eq!(updated.adjustments, seeded.adjustments);
    assert_eq!(
        updated.encode(),
        seeded.encode().replace(
            "\"process_version\":2,",
            &format!("\"process_version\":{latest},"),
        ),
        "only the process changed"
    );
    assert_eq!(stored(0).history().len(), 3, "one step");
    assert_eq!(app.get_undo_label(), "Undo Update Process");
    assert_eq!(app.get_process_version(), latest);
    assert!(widgets::find(&ui.app, "develop.update_process").is_err());
    let amount = scroll_panel_to(&mut ui, "slider.detail.sharpen_amount");
    assert_eq!(amount.to_json()["enabled"], true);
    assert_eq!(
        widgets::find(&ui.app, "develop.process")
            .expect("process")
            .to_json()["label"],
        format!("Process {latest}")
    );
    assert!(!commands.is_enabled("develop.update_process"));
    ui.snapshot("process-updated");

    // Undo restores process 2 (and the disabled Sharpening); redo updates.
    click_widget(&mut ui, "develop.undo");
    assert_eq!(stored(0).committed(), &seeded);
    assert_eq!(app.get_process_version(), 2);
    assert!(widgets::find(&ui.app, "develop.update_process").is_ok());
    assert!(commands.is_enabled("develop.update_process"));
    click_widget(&mut ui, "develop.redo");
    assert_eq!(stored(0).committed(), &updated);
    assert_eq!(app.get_process_version(), latest);
    assert!(widgets::find(&ui.app, "develop.update_process").is_err());

    // The thumbnail is developed anew under the latest process.
    ui.press_key(Key::Escape);
    assert!(app.global::<LibraryState>().get_active());
    wait_for(&mut ui, &library, "photo 0 re-developed", |ui, library| {
        library.is_idle() && tile_pixels(&ui.app, 0) != process_2[0]
    });
    assert_eq!(library.borrow().developed_count(), 4);
    let photo_0 = tile_pixels(&app, 0);

    // The Library: the rest of the selection, as one step.
    assert_eq!(app.global::<LibraryState>().get_selection_outdated(), 0);
    assert!(!commands.is_enabled("develop.update_process"));
    ui.shortcut(&[Key::Control], 'a');
    assert_eq!(app.global::<LibraryState>().get_selection_outdated(), 2);
    assert!(commands.is_enabled("develop.update_process"));
    let (at, _) = menu_item(&mut ui, "Photo", "Update to Current Process");
    ui.click(at.x, at.y);
    ui.render();
    assert!(sync.get_dialog_open());
    assert!(!sync.get_preview_pair(), "batch doesn't render each photo");
    assert!(sync.get_dialog_note().contains("2 selected photos"));
    assert_eq!(stored(1).committed(), &seeded);
    click_widget(&mut ui, "settings.confirm");
    for index in 0..3 {
        let document = stored(index);
        assert_eq!(document.committed(), &updated, "photo {index}");
        assert_eq!(document.history().undo_label(), Some("Update Process"));
    }
    assert_eq!(
        app.global::<CullState>().get_undo_label(),
        "Undo Update Process (2 Photos)"
    );
    assert_eq!(app.global::<LibraryState>().get_selection_outdated(), 0);
    assert!(!commands.is_enabled("develop.update_process"));
    wait_for(
        &mut ui,
        &library,
        "photos 1 and 2 re-developed",
        |ui, library| {
            library.is_idle()
                && (1..3).all(|index| tile_pixels(&ui.app, index) != process_2[index as usize])
        },
    );
    let updated_tiles: Vec<_> = (0..3).map(|index| tile_pixels(&app, index)).collect();
    assert_eq!(updated_tiles[0], photo_0, "photo 0 was already current");

    // Undo puts photos 1 and 2 back on process 2, thumbnails and all.
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(stored(0).committed(), &updated);
    for index in 1..3 {
        assert_eq!(stored(index).committed(), &seeded, "photo {index}");
    }
    assert_eq!(app.global::<LibraryState>().get_selection_outdated(), 2);
    wait_for(&mut ui, &library, "the undo", |ui, _| {
        (1..3).all(|index| tile_pixels(&ui.app, index) == process_2[index as usize])
    });
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    for index in 0..3 {
        assert_eq!(stored(index).committed(), &updated, "photo {index}");
    }
    wait_for(&mut ui, &library, "the redo", |ui, _| {
        (0..3).all(|index| tile_pixels(&ui.app, index) == updated_tiles[index as usize])
    });

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(process_checks;
    update_process_enables_sharpening_keeps_the_edits_and_undoes,
);
