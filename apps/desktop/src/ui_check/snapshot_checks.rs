use super::*;

/// Before/after screenshots for the UI rollout (#264): the Library,
/// Develop, the crop panel, the Export and Copy Settings dialogs and the
/// Photo menu, in Graphite and Warm, at 13" (1440x891) and
/// 27" (2560x1440), both at 2x as on a Retina screen. Drawn by the software
/// renderer, so Develop's viewport is empty (no GPU). Run with
/// `PHOTO_WORKFLOW_UI_SNAPSHOT=/path/prefix cargo test --release -p
/// photo-workflow-desktop -- --ignored ui_rollout_screenshots`.
pub(super) fn ui_rollout_screenshots() {
    use i_slint_core::window::WindowInner;
    use serde_json::{Value, json};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-rollout-shots-{}", std::process::id()));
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
    let installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| {
        commands
            .execute(id, &params)
            .unwrap_or_else(|error| panic!("{id}: {error:?}"));
    };
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let resize = |ui: &mut Harness, (width, height): (u32, u32)| {
        ui.dispatch(WindowEvent::ScaleFactorChanged { scale_factor: 2.0 });
        let size = (width * 2, height * 2);
        ui.window.set_size(PhysicalSize::new(size.0, size.1));
        ui.size = size;
        ui.pixels = vec![PremultipliedRgbaColor::default(); (size.0 * size.1) as usize];
        ui.render();
    };
    let larger = commands.contains("appearance.larger_text");
    for theme in ["graphite", "warm"] {
        run("appearance.theme", json!({ "name": theme }));
        for (screen, size) in [("13", (1440, 891)), ("27", (2560, 1440))] {
            resize(&mut ui, size);
            let shot = |ui: &mut Harness, what: &str| {
                ui.render();
                ui.snapshot(&format!("{theme}-{screen}-{what}"));
            };
            let _ = commands.execute("view.grid", &Value::Null);
            ui.press_key(Key::Home);
            shot(&mut ui, "1-library");
            run("view.develop", Value::Null);
            // A stand-in photo, so the crop tool opens (no GPU here).
            ui.editor.develop.set_test_photo(develop::TestPhoto {
                stored: IMAGE,
                orientation: develop_pyramid::Orientation::NORMAL,
                default_crop: None,
                lens: None,
                dynamic_range: None,
                chromatic: false,
            });
            ui.editor.sync_ui(&ui.app);
            app.set_controls_enabled(true);
            shot(&mut ui, "2-develop");
            run("crop.toggle", Value::Null);
            shot(&mut ui, "3-crop");
            run("crop.cancel", Value::Null);
            run("export.open", Value::Null);
            shot(&mut ui, "4-export");
            app.global::<ExportState>().invoke_close_dialog();
            run("settings.copy", Value::Null);
            shot(&mut ui, "5-copy-settings");
            app.global::<SettingsSync>().invoke_cancel();
            menu_item(&mut ui, "Photo", "Copy Settings…");
            shot(&mut ui, "6-settings");
            WindowInner::from_pub(ui.app.window()).close_all_popups();
            if larger {
                run("appearance.larger_text", json!({ "enabled": true }));
                shot(&mut ui, "7-develop-larger");
                run("crop.toggle", Value::Null);
                shot(&mut ui, "8-crop-larger");
                run("crop.cancel", Value::Null);
                run("appearance.larger_text", json!({ "enabled": false }));
            }
        }
    }
    installed.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(snapshot_checks;
    #[ignore = "writes screenshots for a pull request"]
    ui_rollout_screenshots,
);
