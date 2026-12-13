use super::*;

pub(super) fn culling_keys_badges_undo_auto_advance_and_relaunch() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-culling-check-{}", std::process::id()));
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
        Some(paths.clone()),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let cull = app.global::<CullState>();
    let ids: Vec<PhotoId> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    let state_of = |index: usize| library.borrow().culling_of(&ids[index]).expect("culling");
    let unreviewed = Culling::default();
    assert_eq!(state_of(0), unreviewed);
    assert!(!cull.get_can_undo());

    // P, 3 and 6 pick, rate and label the selected photo, with badges.
    ui.key('p');
    ui.key('3');
    ui.key('6');
    ui.render();
    assert_eq!(state_of(0), culling(Flag::Picked, 3, ColorLabel::Red));
    let tile = tile_at(&ui.app, 0);
    assert_eq!((tile.flag, tile.rating, tile.label), (1, 3, 1));
    assert!(cull.get_can_undo());
    assert_eq!(cull.get_undo_label(), "Undo Red Label");
    // The same label key again clears it; 0 clears the stars.
    ui.key('6');
    assert_eq!(state_of(0).color_label, ColorLabel::None);
    ui.key('0');
    assert_eq!(state_of(0).rating, 0);
    ui.key('3');
    ui.key('6');
    ui.snapshot("culling-1-badges");

    // Shift-Right extends the selection; X rejects both as one step that
    // Cmd-Z undoes and Cmd-Shift-Z redoes.
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    assert_eq!(library.borrow().selection_ids(), ids[..2].to_vec());
    let status = || app.global::<LibraryState>().get_status_label();
    assert!(status().contains("2 photos selected"), "{}", status());
    ui.key('x');
    assert_eq!(state_of(0).flag, Flag::Rejected);
    assert_eq!(state_of(1).flag, Flag::Rejected);
    assert_eq!(state_of(0).rating, 3, "only the flag changes");
    assert_eq!(cull.get_undo_label(), "Undo Reject (2 Photos)");
    ui.render();
    ui.snapshot("culling-2-rejected-pair");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(state_of(0), culling(Flag::Picked, 3, ColorLabel::Red));
    assert_eq!(state_of(1), unreviewed, "undo restores never-reviewed");
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    assert_eq!(state_of(1).flag, Flag::Rejected);
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(state_of(1), unreviewed);
    assert_eq!(
        library.borrow().selection_ids().len(),
        2,
        "undo keeps the selection"
    );

    // Esc collapses the selection to the current photo.
    ui.press_key(Key::Escape);
    assert!(
        app.global::<LibraryState>().get_active(),
        "Esc stays in the grid"
    );
    assert_eq!(library.borrow().selection_ids(), vec![ids[1].clone()]);

    // Auto-advance (the Photo menu toggle) moves on after each rating, as
    // Shift with a flag letter does once.
    cull.set_auto_advance(true);
    ui.key('5');
    assert_eq!(state_of(1).rating, 5);
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    cull.set_auto_advance(false);
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], 'U');
    assert_eq!(state_of(0).flag, Flag::Unflagged);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    ui.key('u');
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]), "no advance");

    // In Develop the keys cull the open photo, and the filmstrip badge
    // follows it. Develop has no culling chip (#190): a toast says what the
    // key did.
    ui.key('d');
    ui.render();
    assert!(!app.global::<LibraryState>().get_active());
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[1]));
    ui.key('2');
    ui.key('8');
    ui.key('p');
    assert_eq!(state_of(1), culling(Flag::Picked, 2, ColorLabel::Green));
    let info = cull.get_develop();
    assert!(info.available);
    assert_eq!((info.flag, info.rating, info.label), (1, 2, 3));
    assert!(cull.get_toast_visible());
    assert_eq!(cull.get_toast(), "Pick");
    ui.render();
    let toast =
        crate::control::widgets::find(&ui.app, "develop.cull_toast").expect("the toast shows");
    assert_eq!(toast.label.as_deref(), Some("Pick"));
    ui.snapshot("culling-3-develop");
    // Photo ▸ Undo (Alt-Cmd-Z) undoes culling in Develop too.
    ui.shortcut(&[Key::Control, Key::Alt], 'z');
    assert_eq!(state_of(1).flag, Flag::Unflagged);
    assert_eq!(cull.get_develop().flag, 0);
    // Shift-X rejects and opens the next photo of the sequence.
    ui.shortcut(&[Key::Shift], 'X');
    assert_eq!(state_of(1).flag, Flag::Rejected);
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[2]));
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    let info = cull.get_develop();
    assert!(info.available, "the badge shows the new photo");
    assert_eq!((info.flag, info.rating, info.label), (0, 0, 0));
    ui.press_key(Key::Escape);
    assert!(app.global::<LibraryState>().get_active());
    ui.render();
    assert_eq!(tile_at(&ui.app, 1).flag, -1);
    assert_eq!(selected_tile(&ui.app), Some(2));

    let expected: Vec<Culling> = (0..3).map(state_of).collect();
    assert_eq!(
        expected,
        vec![
            culling(Flag::Unflagged, 3, ColorLabel::Red),
            culling(Flag::Rejected, 2, ColorLabel::Green),
            unreviewed,
        ]
    );

    // A relaunch reads the same culling back from the catalog.
    library.borrow_mut().shutdown();
    drop(library);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("reopen");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let reopened: Vec<Culling> = ids
        .iter()
        .map(|id| library.borrow().culling_of(id).expect("culling"))
        .collect();
    assert_eq!(reopened, expected);
    assert!(
        !app.global::<CullState>().get_can_undo(),
        "history is per session"
    );
    let tile = tile_at(&ui.app, 1);
    assert_eq!((tile.flag, tile.rating, tile.label), (-1, 2, 3));

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(culling_checks;
    culling_keys_badges_undo_auto_advance_and_relaunch,
);
