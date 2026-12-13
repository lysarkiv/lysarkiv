use super::*;

fn assert_current_visible(ui: &Harness, index: usize) {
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

fn settle_layout(ui: &mut Harness) {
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

#[test]
fn grid_return_keeps_position_and_reveals_the_current_photo() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-grid-return-{}", std::process::id()));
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
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
