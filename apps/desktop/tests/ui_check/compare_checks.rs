use super::*;

pub(super) fn compare_keys_swap_pick_cull_and_filmstrip() {
    require_raw_fixtures!(@three);
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-compare-check-{}", std::process::id()));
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
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let compare = app.global::<CompareState>();
    let strip = app.global::<FilmstripState>();
    let ids = grid_ids(&library);
    let name = |index: usize| {
        let sequence = library.borrow().sequence();
        let entry = sequence.get(sequence.position(&ids[index]).expect("shown"));
        let path = entry.expect("entry").path.clone();
        path.file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned()
    };
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let flag_of = |index: usize| {
        library
            .borrow()
            .culling_of(&ids[index])
            .expect("culling")
            .flag
    };
    let pair = |ui: &Harness| (open(ui), ui.editor.candidate());
    let both =
        |select: usize, candidate: usize| (Some(ids[select].clone()), Some(ids[candidate].clone()));

    // C on two selected photos compares them in the grid's Compare view
    // (#106): the first on the left (the select), the second on the right.
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.key('c');
    ui.render();
    assert!(!state.get_active(), "no grid");
    assert!(compare.get_active());
    assert_eq!(layout::View::of(&app), layout::View::Compare);
    assert_eq!(pair(&ui), both(0, 1));
    assert_eq!(compare.get_candidate_name(), name(1).as_str());
    assert_eq!(compare.get_active_pane(), 0);
    assert!(compare.get_linked());
    ui.snapshot("compare-1-pair");

    // Left/Right bring in another candidate, skipping the select.
    ui.press_key(Key::RightArrow);
    assert_eq!(pair(&ui), both(0, 2));
    assert_eq!(compare.get_candidate_name(), name(2).as_str());
    ui.press_key(Key::RightArrow);
    assert_eq!(pair(&ui), both(0, 2), "the end");
    ui.press_key(Key::LeftArrow);
    assert_eq!(pair(&ui), both(0, 1));
    ui.press_key(Key::LeftArrow);
    assert_eq!(pair(&ui), both(0, 1), "only the select is before");

    // Shift+Left and Shift+Right choose a side; Tab switches.
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    assert_eq!(compare.get_active_pane(), 1);
    assert_eq!(pair(&ui), both(0, 1), "Shift+Right does not advance");
    ui.shortcut(&[Key::Shift], Key::LeftArrow.into());
    assert_eq!(compare.get_active_pane(), 0);

    // Tab makes the candidate active; culling keys cull it, without
    // advancing; its badge follows.
    ui.press_key(Key::Tab);
    assert_eq!(compare.get_active_pane(), 1);
    ui.key('p');
    assert_eq!(flag_of(1), Flag::Picked);
    assert_eq!(flag_of(0), Flag::Unflagged);
    assert_eq!(pair(&ui), both(0, 1));
    assert_eq!(compare.get_candidate_cull().flag, 1);
    ui.key('u');
    assert_eq!(flag_of(1), Flag::Unflagged);
    assert_eq!(compare.get_candidate_cull().flag, 0);

    // S swaps: the candidate opens for editing, the active side follows.
    ui.key('s');
    assert_eq!(pair(&ui), both(1, 0));
    assert_eq!(compare.get_active_pane(), 0);
    assert_eq!(compare.get_candidate_name(), name(0).as_str());
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));

    // Return picks the active side: here the candidate wins, moves left,
    // and the next photo comes in.
    ui.press_key(Key::Tab);
    ui.press_key(Key::Return);
    assert_eq!(flag_of(0), Flag::Picked);
    assert_eq!(flag_of(1), Flag::Unflagged);
    assert_eq!(pair(&ui), both(0, 2));
    assert_eq!(compare.get_active_pane(), 0);
    // L unlinks and relinks zoom and pan.
    ui.key('l');
    assert!(!compare.get_linked());
    ui.key('l');
    assert!(compare.get_linked());

    // The filmstrip opens another photo beside the same candidate, or
    // swaps when it is the candidate.
    strip.invoke_clicked(1);
    assert_eq!(pair(&ui), both(1, 2));
    strip.invoke_clicked(2);
    assert_eq!(pair(&ui), both(2, 1));

    // Esc ends the comparison in the grid, with the pair selected.
    ui.press_key(Key::Escape);
    assert!(!compare.get_active());
    assert!(state.get_active());
    assert_eq!(ui.editor.candidate(), None);
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    assert_eq!(library.borrow().selection_ids().len(), 2);
    ui.render();
    ui.snapshot("compare-2-ended");

    // D opens the selected photo in Develop.
    ui.key('d');
    assert!(!state.get_active());
    assert_eq!(layout::View::of(&app), layout::View::Develop);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    ui.press_key(Key::RightArrow);
    assert_eq!(
        open(&ui),
        Some(ids[2].clone()),
        "Right steps again, at the end"
    );
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()));

    // C in Develop compares the open photo with the next; D opens the
    // active side in Develop again, the candidate here.
    ui.key('c');
    assert_eq!(pair(&ui), both(1, 2));
    ui.press_key(Key::Tab);
    ui.key('d');
    assert!(!compare.get_active());
    assert!(!state.get_active());
    assert_eq!(pair(&ui), (Some(ids[2].clone()), None));
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));

    // G ends a comparison too and shows the grid.
    ui.press_key(Key::LeftArrow);
    ui.key('c');
    assert_eq!(pair(&ui), both(1, 2));
    ui.key('g');
    assert!(state.get_active());
    assert!(!compare.get_active());
    assert_eq!(ui.editor.candidate(), None);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));

    // A filter that hides the picked photo still compares the shown ones.
    app.global::<Commands>()
        .invoke_run("library.filter".into(), r#"{"flag":"unflagged"}"#.into());
    assert_eq!(grid_ids(&library), vec![ids[1].clone(), ids[2].clone()]);
    ui.press_key(Key::Home);
    ui.key('c');
    assert_eq!(pair(&ui), both(1, 2));
    ui.press_key(Key::RightArrow);
    ui.press_key(Key::LeftArrow);
    assert_eq!(pair(&ui), both(1, 2), "photo 0 is filtered out");
    ui.press_key(Key::Escape);
    assert!(state.get_active());

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Runs the renderer and the pump timer until both sides of the
/// comparison are open and composed.
fn pump_compare(ui: &Harness, stage: &str) {
    let deadline = Instant::now() + Duration::from_secs(300);
    let compare = ui.app.global::<CompareState>();
    while !(ui.editor.develop.render_report().opened && compare.get_candidate_ready()) {
        assert!(
            Instant::now() < deadline,
            "{stage}: timed out; opened {}, candidate ready {} loading {} status {:?}, pool {:?}",
            ui.editor.develop.render_report().opened,
            compare.get_candidate_ready(),
            compare.get_candidate_loading(),
            compare.get_candidate_status(),
            ui.editor.develop.render_report().pool,
        );
        ui.editor.develop.pump();
        slint::platform::update_timers_and_animations();
        assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// #71: with linked panes, a zoom in one side of a comparison glides both
/// together, and both land where the jump puts them. Needs a GPU adapter;
/// passes without one.
pub(super) fn linked_compare_panes_glide_together() {
    require_raw_fixtures!(@three);
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-compare-ease-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.key('c');
    assert!(ui.app.global::<CompareState>().get_linked());
    pump_compare(&ui, "compare");
    let [Some(leader), Some(candidate)] = ui.editor.develop.view_states() else {
        panic!("two panes");
    };
    pump_zoom(&ui, "settle", [Some(leader), Some(candidate)]);
    candidate_chip_clears(&ui);
    let gliding = !crate::motion::zoom_ease(&ui.app).is_zero();

    let mut zoomed = leader;
    zoomed.apply_preset(ZoomPreset::Full);
    let mut following = candidate;
    following.follow(&zoomed);
    // As the view.zoom command and the active pane's 100% button do.
    ui.app.global::<DevelopInput>().invoke_preset("full".into());
    // Both panes glide on one clock: the same start and length, each to
    // its own landing view. (Each composes at its own moment, so the
    // views they last composed may be a few milliseconds apart.)
    let [Some(left), Some(right)] = ui.editor.develop.zoom_eases() else {
        assert!(!gliding, "both panes glide");
        pump_zoom(&ui, "100%", [Some(zoomed), Some(following)]);
        return finish_compare(ui, library, &workspace);
    };
    assert_eq!((left.0, right.0), (zoomed, following), "landing views");
    assert_eq!((left.1, left.2), (right.1, right.2), "one clock");
    let seen = pump_zoom(&ui, "100%", [Some(zoomed), Some(following)]);
    let between = |pane: usize, from: &ViewState, to: &ViewState| {
        seen.iter().filter_map(|views| views[pane]).any(|view| {
            let progress = zoom_progress(&view, from, to);
            progress > 0.0 && progress < 1.0
        })
    };
    assert!(
        between(0, &leader, &zoomed) && between(1, &candidate, &following),
        "both panes pass through views in between: {seen:?}"
    );
    finish_compare(ui, library, &workspace);
}

/// #344: once both sides show, neither has a status chip; the candidate's
/// only said "Decoding RAW" or "Developing" on the way, never its camera
/// or "stored settings".
fn candidate_chip_clears(ui: &Harness) {
    let compare = ui.app.global::<CompareState>();
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut seen = vec![compare.get_candidate_status().to_string()];
    while compare.get_candidate_status() != "" {
        assert!(Instant::now() < deadline, "candidate chip stays: {seen:?}");
        ui.editor.develop.pump();
        slint::platform::update_timers_and_animations();
        let status = compare.get_candidate_status().to_string();
        if seen.last() != Some(&status) {
            seen.push(status);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        seen.iter()
            .all(|status| ["Decoding RAW", develop::DEVELOPING, ""].contains(&status.as_str())),
        "{seen:?}"
    );
    assert_eq!(ui.app.get_status_label(), "", "the open photo's side too");
}

fn finish_compare(ui: Harness, library: Rc<RefCell<LibraryController>>, workspace: &Path) {
    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(workspace);
}

/// #103: with the develop pool running, swapping linked sides (S), and
/// picking the candidate (Tab, Return, which swaps), opened the
/// prefetched photo while the pool was still borrowed, and syncing the
/// panes panicked. So did Pick after an unlinked swap and relinking. The
/// pool needs a GPU adapter; the check passes without one.
pub(super) fn compare_swap_and_pick_with_linked_panes_on_the_develop_pool() {
    require_raw_fixtures!(@three);
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-compare-pool-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    ui.editor.develop.start_on(compositor);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let compare = app.global::<CompareState>();
    let ids = grid_ids(&library);
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let pair = |ui: &Harness| (open(ui), ui.editor.candidate());
    let both =
        |select: usize, candidate: usize| (Some(ids[select].clone()), Some(ids[candidate].clone()));
    let flag_of = |index: usize| {
        library
            .borrow()
            .culling_of(&ids[index])
            .expect("culling")
            .flag
    };

    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.key('c');
    assert_eq!(pair(&ui), both(0, 1));
    assert!(compare.get_linked());
    pump_compare(&ui, "compare");

    // S with linked panes.
    ui.key('s');
    assert_eq!(pair(&ui), both(1, 0));
    pump_compare(&ui, "swap");
    ui.key('s');
    assert_eq!(pair(&ui), both(0, 1));
    pump_compare(&ui, "swap back");

    // Tab, Return: the candidate wins, which swaps.
    ui.press_key(Key::Tab);
    assert_eq!(compare.get_active_pane(), 1);
    ui.press_key(Key::Return);
    assert_eq!(flag_of(1), Flag::Picked);
    assert_eq!(pair(&ui), both(1, 2));
    assert_eq!(compare.get_active_pane(), 0);
    pump_compare(&ui, "switch and pick");

    // Unlinked, a swap makes the candidate side active; Return after
    // relinking picks it, which swaps with linked panes.
    ui.key('l');
    assert!(!compare.get_linked());
    ui.key('s');
    assert_eq!(pair(&ui), both(2, 1));
    assert_eq!(compare.get_active_pane(), 1);
    pump_compare(&ui, "unlinked swap");
    ui.key('l');
    assert!(compare.get_linked());
    ui.press_key(Key::Return);
    assert_eq!(pair(&ui), both(1, 2));
    pump_compare(&ui, "relinked pick");

    // #106: D on the candidate side opens it in Develop (a swap, then the
    // end of the comparison); C from Develop compares again; Esc ends in
    // the grid with the pair selected.
    ui.press_key(Key::Tab);
    ui.key('d');
    assert!(!compare.get_active());
    assert!(!app.global::<LibraryState>().get_active());
    assert_eq!(pair(&ui), (Some(ids[2].clone()), None));
    pump_develop(&ui, "develop the candidate");
    ui.key('c');
    assert!(compare.get_active());
    pump_compare(&ui, "compare from Develop");
    ui.press_key(Key::Escape);
    assert!(!compare.get_active());
    assert!(app.global::<LibraryState>().get_active());
    assert_eq!(library.borrow().selection_ids().len(), 2);
    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(compare_checks;
    compare_keys_swap_pick_cull_and_filmstrip,
    linked_compare_panes_glide_together,
    compare_swap_and_pick_with_linked_panes_on_the_develop_pool,
);
