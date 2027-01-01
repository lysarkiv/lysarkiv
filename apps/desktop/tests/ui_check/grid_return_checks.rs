use super::*;

pub(super) fn assert_current_visible(ui: &Harness, index: usize) {
    let (_, grid_y, _, grid_height) = crate::control::widgets::find(&ui.app, "grid")
        .expect("grid")
        .rect();
    let (_, y, _, height) = crate::control::widgets::find(&ui.app, &format!("grid.{index}"))
        .expect("current tile")
        .rect();
    assert!(
        y >= grid_y - 0.5 && y + height <= grid_y + grid_height + 0.5,
        "photo {index}: {y}..{} outside grid {grid_y}..{}",
        y + height,
        grid_y + grid_height
    );
}

pub(super) fn settle_layout(ui: &mut Harness) {
    for _ in 0..3 {
        ui.wait(1);
        ui.render();
    }
}

fn assert_current_info(ui: &Harness, index: usize) {
    let expected = format!("Name: photo-{index:03}.pef");
    assert!(
        crate::control::widgets::list(&ui.app)
            .iter()
            .any(|widget| widget.label.as_deref() == Some(expected.as_str())),
        "Info shows {expected}"
    );
}

pub(super) fn open_grid(name: &str) -> (PathBuf, Harness, Rc<RefCell<LibraryController>>) {
    let workspace = std::env::temp_dir().join(format!("desktop-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("photos");
    std::fs::create_dir_all(&folder).expect("photos");
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    for index in 0..120 {
        let path = folder.join(format!("photo-{index:03}.pef"));
        if std::fs::hard_link(&fixture, &path).is_err() {
            std::fs::copy(&fixture, &path).expect("copy fixture");
        }
    }
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    let library = test_library(
        &ui,
        library::LibraryPaths {
            catalog,
            cache_dir: workspace.join("cache"),
        },
    );
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&folder).expect("open");
    browse::show_grid(&ui.app, &library);
    let deadline = Instant::now() + Duration::from_secs(60);
    while library.borrow().photos().len() < 120 || !library.borrow().is_idle() {
        library.borrow_mut().drain();
        settle_layout(&mut ui);
        assert!(Instant::now() < deadline, "indexing timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    (workspace, ui, library)
}

pub(super) fn close(workspace: PathBuf, ui: Harness, library: Rc<RefCell<LibraryController>>) {
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn grid_scrollbar_tracks_the_viewport_and_drags_to_the_end() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let (workspace, mut ui, library) = open_grid("grid-scrollbar");
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let (x, y, width, height) = crate::control::widgets::find(&app, "grid")
        .expect("grid")
        .rect();
    let gutter_x = x + width - 4.0;
    let middle = y + height / 2.0;
    let pixel_at = |ui: &Harness, y: f32| ui.pixel(gutter_x as u32, y as u32);
    let track = pixel_at(&ui, y + height - 12.0);

    assert_eq!(state.get_viewport_y(), 0.0);
    assert_ne!(pixel_at(&ui, y + 12.0), track);
    ui.dispatch(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(x + width / 2.0, middle),
        delta_x: 0.0,
        delta_y: -height,
    });
    settle_layout(&mut ui);
    assert!(state.get_viewport_y() < 0.0, "the wheel scrolls the grid");
    assert_eq!(pixel_at(&ui, y + 12.0), track);

    // Return to the top, grab the visible thumb, then drag it past the end.
    state.set_viewport_y(0.0);
    settle_layout(&mut ui);
    ui.press(gutter_x, y + 12.0);
    assert_eq!(
        state.get_viewport_y(),
        0.0,
        "grabbing the thumb doesn't jump"
    );
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(gutter_x, y + height + 20.0),
    });
    ui.release(gutter_x, y + height + 20.0);
    settle_layout(&mut ui);
    assert!((state.get_viewport_y() + state.get_content_height() - height).abs() < 0.5);
    assert_current_visible(&ui, 119);
    assert_ne!(pixel_at(&ui, y + height - 12.0), track);

    close(workspace, ui, library);
}

#[test]
fn grid_return_keeps_position_and_reveals_the_current_photo() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let (workspace, mut ui, library) = open_grid("grid-return");
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    for (info, header) in [(false, true), (true, true), (true, false)] {
        ui.editor
            .commands
            .execute("view.info", &serde_json::json!({ "shown": info }))
            .expect("grid Info");
        ui.editor
            .commands
            .execute("view.header", &serde_json::json!({ "shown": header }))
            .expect("grid header");
        settle_layout(&mut ui);
        for key in ['e', 'd'] {
            for index in [90, 119] {
                library.borrow_mut().select_index(index);
                settle_layout(&mut ui);
                let id = library.borrow().selected_id().cloned();
                let selection = library.borrow().selection_ids();
                let scroll = state.get_viewport_y();
                assert!(scroll < -500.0, "beyond the first visible rows");
                assert_current_visible(&ui, index);
                ui.key(key);
                ui.editor
                    .commands
                    .execute("view.header", &serde_json::json!({ "shown": !header }))
                    .expect("other view's header");
                for _ in 0..3 {
                    library.borrow_mut().drain();
                    ui.wait(1);
                    ui.render();
                }
                assert!(!state.get_active());
                ui.press_key(Key::Escape);
                settle_layout(&mut ui);
                assert_eq!(library.borrow().selected_id().cloned(), id);
                assert_eq!(library.borrow().selection_ids(), selection);
                assert_eq!(
                    state.get_viewport_y(),
                    scroll,
                    "return from {key}, Info={info}, header={header}, photo={index}"
                );
                assert_current_visible(&ui, index);
            }

            for target in [118, 15] {
                let scroll = state.get_viewport_y();
                ui.key(key);
                settle_layout(&mut ui);
                app.global::<FilmstripState>().invoke_clicked(target);
                settle_layout(&mut ui);
                let stepped = library.borrow().selected_id().cloned();
                let selection = library.borrow().selection_ids();
                assert_eq!(library.borrow().selected_index(), Some(target as usize));
                ui.key('g');
                settle_layout(&mut ui);
                assert_eq!(library.borrow().selected_id().cloned(), stepped);
                assert_eq!(library.borrow().selection_ids(), selection);
                if target == 118 {
                    assert_eq!(
                        state.get_viewport_y(),
                        scroll,
                        "nearby photo stays in place"
                    );
                }
                assert_current_visible(&ui, target as usize);
                if info {
                    assert_current_info(&ui, target as usize);
                }
            }
        }
    }
    let pair: Vec<PhotoId> = library.borrow().photos()[90..92]
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    library.borrow_mut().select_ids(&pair, &pair[0]);
    settle_layout(&mut ui);
    let scroll = state.get_viewport_y();
    ui.key('c');
    settle_layout(&mut ui);
    assert!(app.global::<CompareState>().get_active());
    ui.key('g');
    settle_layout(&mut ui);
    assert_eq!(library.borrow().selected_id(), Some(&pair[0]));
    assert_eq!(library.borrow().selection_ids(), pair);
    assert_eq!(
        state.get_viewport_y(),
        scroll,
        "Compare also keeps position"
    );
    assert_current_visible(&ui, 90);
    close(workspace, ui, library);
}

fn bottom_of(ui: &Harness, id: &str) -> f32 {
    let (_, y, _, height) = crate::control::widgets::find(&ui.app, id)
        .unwrap_or_else(|error| panic!("{id}: {error}"))
        .rect();
    y + height
}

// Export's and Import's status bars sit below the stage; the grid, its
// last row and the current photo stay fully above them.
#[test]
fn grid_stays_above_the_status_bars() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let (workspace, mut ui, library) = open_grid("grid-status-bars");
    let app = ui.app.clone_strong();
    app.global::<ExportState>().set_status_visible(true);
    settle_layout(&mut ui);
    let (_, bars_top, _, _) = crate::control::widgets::find(&ui.app, "export.dismiss")
        .expect("export status")
        .rect();
    let bars_top = bars_top - 4.0;
    assert_eq!(bars_top + 30.0, ui.app.window().size().height as f32);
    let above = |ui: &Harness, id: &str, top: f32| {
        let bottom = bottom_of(ui, id);
        assert!(bottom <= top + 0.5, "{id} ends at {bottom}, bars at {top}");
    };
    above(&ui, "grid", bars_top);
    library.borrow_mut().select_index(119);
    settle_layout(&mut ui);
    above(&ui, "grid.119", bars_top);

    library.borrow_mut().select_index(60);
    settle_layout(&mut ui);
    for _ in 0..12 {
        ui.press_key(Key::DownArrow);
        settle_layout(&mut ui);
        let index = library.borrow().selected_index().expect("current");
        above(&ui, &format!("grid.{index}"), bars_top);
    }

    let scroll = app.global::<LibraryState>().get_viewport_y();
    ui.key('d');
    settle_layout(&mut ui);
    ui.press_key(Key::Escape);
    settle_layout(&mut ui);
    assert_eq!(app.global::<LibraryState>().get_viewport_y(), scroll);
    let index = library.borrow().selected_index().expect("current");
    above(&ui, &format!("grid.{index}"), bars_top);

    // Import's bar stacks below Export's. The import sync hides it again
    // on the next timer when nothing imports, so read the layout at once.
    let import = app.global::<ImportState>();
    import.set_status_label("Importing 3 of 10".into());
    import.set_status_visible(true);
    let (_, import_top, _, _) = crate::control::widgets::find(&ui.app, "import.status")
        .expect("import status")
        .rect();
    assert_eq!(import_top, bars_top);
    let bars_top = bars_top - 30.0;
    above(&ui, "grid", bars_top);
    close(workspace, ui, library);
}
