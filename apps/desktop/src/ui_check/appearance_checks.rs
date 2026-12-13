use super::*;

/// Settings window’s Appearance section (#94): Graphite by default; Warm applies live,
/// with no restart, and is remembered app-wide. The checked choices
/// follow the theme however it was chosen, and a checked item stays
/// checked when chosen again.
pub(super) fn appearance_menu_switches_the_theme_live_and_it_is_remembered() {
    use crate::appearance::Theme;

    let workspace =
        std::env::temp_dir().join(format!("desktop-appearance-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let launch = || {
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
        browse::install_callbacks(&ui.app, &library, &ui.editor);
        browse::show_grid(&ui.app, &library);
        ui.render();
        (ui, library)
    };
    let checks = |ui: &mut Harness| {
        let appearance = ui.app.global::<Appearance>();
        (
            appearance.get_theme() == crate::Theme::Graphite,
            appearance.get_theme() == crate::Theme::Warm,
        )
    };
    let choose = |ui: &mut Harness, title: &str| {
        ui.editor
            .commands
            .execute(
                "appearance.theme",
                &serde_json::json!({"name": title.to_lowercase()}),
            )
            .expect("theme");
        ui.render();
    };
    let theme = |ui: &Harness| Theme::of(&ui.app);
    let background = |ui: &Harness| ui.app.global::<Palette>().get_background();
    let rgb = |hex: u32| {
        let [_, r, g, b] = hex.to_be_bytes();
        slint::Color::from_rgb_u8(r, g, b)
    };
    // A pixel of the window's own background, below the empty grid.
    let window_pixel = |ui: &Harness| ui.pixel(WIDTH / 2, HEIGHT - 4);
    let layout_file = || std::fs::read_to_string(catalog.with_extension("preferences"));

    let (mut ui, library) = launch();
    assert_eq!(theme(&ui), Theme::Graphite, "the default");
    assert_eq!(background(&ui), rgb(0x151515));
    assert_eq!(checks(&mut ui), (true, false));
    let graphite_pixel = window_pixel(&ui);

    choose(&mut ui, "Warm");
    assert_eq!(theme(&ui), Theme::Warm);
    assert_eq!(background(&ui), rgb(0x13110e), "applied live");
    assert_ne!(window_pixel(&ui), graphite_pixel, "the window repaints");
    assert_eq!(checks(&mut ui), (false, true), "the menu follows");
    choose(&mut ui, "Warm");
    assert_eq!(theme(&ui), Theme::Warm);
    assert_eq!(
        checks(&mut ui),
        (false, true),
        "a checked item stays checked"
    );
    assert!(layout_file().expect("saved").contains("appearance=warm\n"));

    // The command (and so the control channel's `ui.theme`) moves the
    // check marks too.
    ui.editor
        .commands
        .execute(
            "appearance.theme",
            &serde_json::json!({ "name": "graphite" }),
        )
        .expect("graphite");
    ui.render();
    assert_eq!(theme(&ui), Theme::Graphite);
    assert_eq!(window_pixel(&ui), graphite_pixel);
    assert_eq!(checks(&mut ui), (true, false));
    assert!(
        layout_file()
            .expect("saved")
            .contains("appearance=graphite\n")
    );
    assert!(
        ui.editor
            .commands
            .execute("appearance.theme", &serde_json::json!({ "name": "sepia" }))
            .is_err()
    );

    choose(&mut ui, "Warm");
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);

    // A relaunch on the same catalog comes back Warm (on a thread of its
    // own: Slint's platform is set once per thread).
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let (mut ui, library) = launch();
                assert_eq!(theme(&ui), Theme::Warm, "remembered");
                assert_eq!(background(&ui), rgb(0x13110e));
                assert_eq!(checks(&mut ui), (false, true));
                library.borrow_mut().shutdown();
            })
            .join()
            .expect("second launch");
    });
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Settings window’s Appearance section, Larger Text (#264) sets the type scale one step
/// larger live, through the menu or `appearance.larger_text`, and a
/// relaunch remembers it.
pub(super) fn larger_text_menu_item_switches_the_type_scale_and_it_is_remembered() {
    use crate::control::widgets;

    let workspace =
        std::env::temp_dir().join(format!("desktop-larger-text-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let launch = || {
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
        browse::install_callbacks(&ui.app, &library, &ui.editor);
        browse::show_grid(&ui.app, &library);
        ui.render();
        (ui, library)
    };
    let checked = |ui: &mut Harness| ui.app.global::<Appearance>().get_larger_text();
    let choose = |ui: &mut Harness| {
        ui.editor
            .commands
            .execute("appearance.larger_text", &serde_json::json!({}))
            .expect("larger text");
        ui.render();
    };
    let sizes = |ui: &Harness| {
        let metrics = ui.app.global::<Metrics>();
        (
            metrics.get_font_sm(),
            metrics.get_font_body(),
            metrics.get_font_title(),
        )
    };
    let layout_file = || std::fs::read_to_string(catalog.with_extension("preferences"));
    let mode_width = |ui: &Harness| {
        widgets::find(&ui.app, "mode.library")
            .expect("mode")
            .rect()
            .2
    };

    let (mut ui, library) = launch();
    assert_eq!(sizes(&ui), (11.0, 12.0, 14.0), "B's scale is the default");
    assert!(!checked(&mut ui));
    let narrow = mode_width(&ui);

    choose(&mut ui);
    assert_eq!(sizes(&ui), (12.0, 13.0, 15.0), "C's scale, live");
    assert!(checked(&mut ui), "the menu follows");
    assert!(mode_width(&ui) > narrow, "the toolbar's labels grow");
    assert!(
        layout_file()
            .expect("saved")
            .contains("appearance.text=larger\n")
    );

    // The command (and so the control channel) sets it, or toggles it
    // without `enabled`.
    let run = |ui: &mut Harness, params: serde_json::Value| {
        ui.editor
            .commands
            .execute("appearance.larger_text", &params)
            .expect("larger text");
        ui.render();
    };
    run(&mut ui, serde_json::json!({ "enabled": false }));
    assert_eq!(sizes(&ui), (11.0, 12.0, 14.0));
    assert!(!checked(&mut ui));
    assert!(
        layout_file()
            .expect("saved")
            .contains("appearance.text=normal\n")
    );
    run(&mut ui, serde_json::json!({}));
    assert_eq!(sizes(&ui), (12.0, 13.0, 15.0), "toggled");
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);

    // A relaunch on the same catalog comes back larger (on a thread of its
    // own: Slint's platform is set once per thread).
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let (mut ui, library) = launch();
                assert_eq!(sizes(&ui), (12.0, 13.0, 15.0), "remembered");
                assert!(checked(&mut ui));
                library.borrow_mut().shutdown();
            })
            .join()
            .expect("second launch");
    });
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(appearance_checks;
    appearance_menu_switches_the_theme_live_and_it_is_remembered,
    larger_text_menu_item_switches_the_type_scale_and_it_is_remembered,
);
