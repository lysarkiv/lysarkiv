use super::*;

/// A Library with the three fixtures in its grid, for the Loupe's checks.
fn loupe_library(
    name: &str,
) -> (
    Harness,
    Rc<RefCell<LibraryController>>,
    PathBuf,
    Vec<PhotoId>,
) {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-loupe-{name}-{}", std::process::id()));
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
    let ids = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    (ui, library, workspace, ids)
}

/// The Loupe (#190) opens from every view and leaves to every view: E
/// from the grid, Develop, Compare and Survey, Space and Return from the
/// grid; Return, Esc and G back to the grid, D to Develop, C to Compare
/// and N to Survey. Space in the Loupe toggles the zoom, Fit and 100 % or
/// the last zoom used (#196).
pub(super) fn the_loupe_is_entered_and_left_from_every_view() {
    require_raw_fixtures!(@three);
    use crate::control::widgets;

    let (mut ui, library, workspace, ids) = loupe_library("views");
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let state = app.global::<LibraryState>();
    let loupe = app.global::<LoupeState>();
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let view = |ui: &mut Harness| {
        ui.render();
        layout::View::of(&ui.app)
    };
    let in_loupe = |ui: &mut Harness| {
        assert_eq!(view(ui), layout::View::Loupe);
        assert!(crate::loupe::active(&ui.app));
        assert!(shown(ui, "info"), "the Info panel");
        assert!(!shown(ui, "slider.light.exposure"), "no develop controls");
        assert!(shown(ui, "develop.viewport"));
        assert!(shown(ui, "filmstrip"));
        assert!(shown(ui, "cull.status"), "the culling chip");
    };
    let in_grid = |ui: &mut Harness| {
        assert_eq!(view(ui), layout::View::Library);
        assert!(!ui.app.global::<LoupeState>().get_active());
        assert!(!shown(ui, "info"));
    };

    // From the grid: E, Space and Return open the selected photo; G, Esc
    // and Return return with it still selected.
    ui.press_key(Key::RightArrow);
    assert!(commands.is_enabled("view.loupe"));
    ui.key('e');
    in_loupe(&mut ui);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    assert!(!commands.is_enabled("view.loupe"), "already showing");
    ui.key('g');
    in_grid(&mut ui);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    ui.press_key(Key::Space);
    in_loupe(&mut ui);
    // Space zooms instead (#196): Fit to 100 %, back to Fit, and after 1:2
    // and Fit, to 1:2. A stand-in photo gives the headless view a size.
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: (6000, 4000),
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let zoom = |ui: &Harness| ui.editor.develop.view_state().expect("view").zoom();
    let fitted = |ui: &Harness| ui.editor.develop.view_state().expect("view").is_fit();
    assert!(fitted(&ui));
    ui.press_key(Key::Space);
    in_loupe(&mut ui);
    assert_eq!(zoom(&ui), 1.0, "Space zooms to 100 %");
    ui.press_key(Key::Space);
    in_loupe(&mut ui);
    assert!(fitted(&ui), "and back to Fit");
    ui.shortcut(&[Key::Control], '2');
    assert_eq!(zoom(&ui), 0.5);
    ui.key('f');
    assert!(fitted(&ui));
    ui.press_key(Key::Space);
    assert_eq!(zoom(&ui), 0.5, "the last zoom used");
    ui.key('z');
    assert!(fitted(&ui), "Z toggles alike");
    ui.editor.develop.clear_test_photo();
    ui.press_key(Key::Return);
    in_grid(&mut ui);
    ui.press_key(Key::Space);
    in_loupe(&mut ui);
    ui.press_key(Key::Return);
    in_grid(&mut ui);
    ui.press_key(Key::Return);
    in_loupe(&mut ui);
    ui.press_key(Key::Return);
    in_grid(&mut ui);
    ui.key('e');
    in_loupe(&mut ui);
    ui.press_key(Key::Escape);
    in_grid(&mut ui);
    assert_eq!(library.borrow().selected_id(), Some(&ids[1]));
    // The header's Loupe button does the same.
    let button = widgets::find(&ui.app, "mode.loupe").expect("Loupe button");
    ui.click(button.point(0.5, 0.5).x, button.point(0.5, 0.5).y);
    in_loupe(&mut ui);
    assert_eq!(
        widgets::find(&ui.app, "mode.loupe")
            .expect("button")
            .to_json()["checked"],
        true
    );

    // D opens Develop on the same photo; E comes back.
    ui.key('d');
    assert_eq!(view(&mut ui), layout::View::Develop);
    assert!(!loupe.get_active());
    assert!(shown(&ui, "slider.light.exposure"));
    assert!(!shown(&ui, "info"));
    assert!(!shown(&ui, "cull.status"), "Develop drops the culling chip");
    assert_eq!(open(&ui), Some(ids[1].clone()));
    ui.key('e');
    in_loupe(&mut ui);
    assert_eq!(open(&ui), Some(ids[1].clone()));

    // C compares the Loupe's photo with the next; E from Compare shows the
    // active side in the Loupe.
    ui.key('c');
    assert_eq!(view(&mut ui), layout::View::Compare);
    assert!(!loupe.get_active(), "Compare replaces the Loupe");
    assert_eq!(ui.editor.candidate(), Some(ids[2].clone()));
    ui.press_key(Key::Tab);
    assert_eq!(app.global::<CompareState>().get_active_pane(), 1);
    ui.key('e');
    in_loupe(&mut ui);
    assert!(ui.editor.candidate().is_none(), "the comparison ended");
    assert_eq!(open(&ui), Some(ids[2].clone()), "the active side");
    // View > Grid ends a comparison in the grid, as G and Esc do;
    // in the grid it is disabled.
    ui.key('c');
    assert_eq!(view(&mut ui), layout::View::Compare);
    assert!(commands.is_enabled("view.grid"));
    commands
        .execute("view.grid", &serde_json::Value::Null)
        .expect("grid");
    in_grid(&mut ui);
    assert!(ui.editor.candidate().is_none(), "the comparison ended");
    assert!(!commands.is_enabled("view.grid"), "already in the grid");
    commands
        .execute("library.select", &serde_json::json!({ "index": 2 }))
        .expect("select");
    ui.key('e');
    in_loupe(&mut ui);

    // N surveys the grid's selection; E shows its active photo.
    ui.key('n');
    ui.render();
    assert!(app.global::<SurveyState>().get_active());
    assert!(state.get_active());
    assert!(!loupe.get_active());
    ui.key('e');
    in_loupe(&mut ui);
    assert!(!app.global::<SurveyState>().get_active());
    assert_eq!(open(&ui), Some(ids[2].clone()));

    // Develop's tools and view modes close on the way in: the before look
    // and the clipping overlay.
    ui.key('d');
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.invoke_focus_current();
    ui.key('y');
    assert!(app.global::<SettingsSync>().get_showing_before());
    ui.key('j');
    assert!(!ui.editor.develop.clipping().is_off());
    ui.key('e');
    in_loupe(&mut ui);
    assert!(!app.global::<SettingsSync>().get_showing_before());
    assert!(ui.editor.develop.clipping().is_off());
    // So do the detail previews, the vignetting falloff and the vignette
    // mask (#189) among them; the Loupe cannot show one.
    for mode in ["falloff", "vignette", "mask"] {
        ui.key('d');
        ui.app.set_controls_enabled(true);
        ui.app.set_loading(false);
        ui.app.invoke_focus_current();
        commands
            .execute("view.detail_preview", &serde_json::json!({ "mode": mode }))
            .expect("detail preview");
        assert_eq!(
            crate::develop::detail_preview_name(ui.editor.develop.detail_preview()),
            mode
        );
        ui.key('e');
        in_loupe(&mut ui);
        assert_eq!(
            ui.editor.develop.detail_preview(),
            crate::develop::ViewPreview::Off
        );
        assert_eq!(
            app.global::<crate::DetailPreview>().get_mode().as_str(),
            "off"
        );
        assert!(
            commands
                .execute("view.detail_preview", &serde_json::json!({ "mode": mode }))
                .is_err(),
            "{mode} is not a Loupe view mode"
        );
    }
    // G goes to the grid, D from there to Develop as before.
    ui.key('g');
    in_grid(&mut ui);
    ui.key('d');
    assert_eq!(view(&mut ui), layout::View::Develop);
    ui.key('g');
    in_grid(&mut ui);

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Culling in the Loupe (#190): the keys cull the shown photo, its chip
/// follows, Auto Advance and Shift move on, Left and Right follow the
/// grid's filtered order with a stand-in at once, Cmd-Z undoes the
/// Library's step, and the develop keys do nothing. Develop keeps the
/// keys, with a toast instead of the chip.
pub(super) fn the_loupe_culls_and_steps_in_the_grids_order() {
    require_raw_fixtures!(@three);
    use crate::control::widgets;

    let (mut ui, library, workspace, ids) = loupe_library("culling");
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let cull = app.global::<CullState>();
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let flag_of = |index: usize| {
        library
            .borrow()
            .culling_of(&ids[index])
            .expect("culling")
            .flag
    };
    let rating_of = |index: usize| {
        library
            .borrow()
            .culling_of(&ids[index])
            .expect("culling")
            .rating
    };

    ui.press_key(Key::Home);
    ui.key('e');
    ui.render();
    assert!(crate::loupe::active(&app));
    assert_eq!(open(&ui), Some(ids[0].clone()));

    // The Info panel (#191) shows the Loupe's photo, in its sections.
    let names: Vec<String> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.file_name().to_owned())
        .collect();
    let name = |index: usize| names[index].clone();
    let info_photo = |ui: &Harness| ui.app.global::<InfoState>().get_photo().to_string();
    assert_eq!(info_photo(&ui), name(0));
    let report = library.borrow().info_report().expect("info");
    assert_eq!(report["photo"], name(0).as_str());
    assert_eq!(report["shown"], true, "the side panel is the Info panel");
    let titles: Vec<&str> = report["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .filter_map(|section| section["title"].as_str())
        .collect();
    for title in ["Camera & Lens", "Exposure", "File"] {
        assert!(titles.contains(&title), "{title} in {titles:?}");
    }
    assert!(widgets::unlabelled(&ui.app).is_empty());
    ui.snapshot("loupe-1-shown");

    // The keys cull the shown photo; the chip follows, no toast.
    ui.key('p');
    ui.key('2');
    ui.key('6');
    assert_eq!(flag_of(0), Flag::Picked);
    assert_eq!(rating_of(0), 2);
    let info = cull.get_develop();
    assert_eq!((info.flag, info.rating, info.label), (1, 2, 1));
    assert!(!cull.get_toast_visible(), "the Loupe shows the chip");
    ui.render();
    let chip = widgets::find(&ui.app, "cull.status").expect("chip");
    assert_eq!(chip.label.as_deref(), Some("Picked, 2 stars, Red label"));
    assert_eq!(open(&ui), Some(ids[0].clone()), "no advance");
    ui.snapshot("loupe-2-culled");

    // Cmd-Z undoes the archive's last step, as in the grid.
    assert_eq!(app.global::<CullState>().get_undo_label(), "Undo Red Label");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(cull.get_develop().label, 0);
    ui.key('6');

    // Shift moves on; so does Auto Advance, staying in the Loupe.
    ui.shortcut(&[Key::Shift], 'X');
    assert_eq!(flag_of(0), Flag::Rejected);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    assert!(crate::loupe::active(&app));
    commands
        .execute("cull.auto_advance", &serde_json::json!({ "on": true }))
        .expect("auto advance");
    ui.key('3');
    assert_eq!(rating_of(1), 3);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    assert_eq!(library.borrow().selected_id(), Some(&ids[2]));
    commands
        .execute("cull.auto_advance", &serde_json::json!({ "on": false }))
        .expect("auto advance off");

    // The develop keys do nothing in the Loupe.
    for letter in ['r', 'q', 'w', 'j', 'y'] {
        ui.key(letter);
    }
    ui.render();
    assert!(!app.global::<CropState>().get_active());
    assert!(!app.global::<SpotState>().get_active());
    assert!(!app.global::<WhiteBalanceState>().get_picking());
    assert!(ui.editor.develop.clipping().is_off());
    assert!(!app.global::<SettingsSync>().get_showing_before());
    for command in [
        "crop.toggle",
        "develop.spot.toggle",
        "develop.set",
        "view.clipping",
        "view.before",
        "settings.paste",
        "settings.copy",
    ] {
        assert!(!commands.is_enabled(command), "{command} in the Loupe");
    }
    assert!(commands.is_enabled("view.zoom") && commands.is_enabled("nav.step"));

    // Left and Right follow the grid's filtered order: rejected photo 0
    // is filtered out, so Left stops at photo 1. Each step shows a
    // stand-in at once and prefetches on.
    commands
        .execute(
            "library.filter",
            &serde_json::json!({ "flag": "unflagged" }),
        )
        .expect("filter");
    ui.render();
    assert_eq!(grid_ids(&library), vec![ids[1].clone(), ids[2].clone()]);
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    assert!(ui.app.get_standin_visible(), "a stand-in shows at once");
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()), "photo 0 is filtered out");
    ui.press_key(Key::RightArrow);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    assert_eq!(info_photo(&ui), name(2), "Info follows the step");
    ui.press_key(Key::RightArrow);
    assert_eq!(open(&ui), Some(ids[2].clone()), "the end");
    commands
        .execute("library.filter", &serde_json::json!({ "clear": true }))
        .expect("clear");

    // Develop keeps the culling keys, without the chip: a toast says what
    // the key did and goes after LibraryMetrics.toast-duration.
    ui.key('d');
    ui.render();
    assert_eq!(layout::View::of(&app), layout::View::Develop);
    ui.key('4');
    assert_eq!(rating_of(2), 4);
    assert!(cull.get_toast_visible());
    assert_eq!(cull.get_toast(), "4 Stars");
    ui.render();
    assert!(widgets::find(&ui.app, "cull.status").is_err(), "no chip");
    let toast = widgets::find(&ui.app, "develop.cull_toast").expect("toast");
    let (x, y, width, height) = toast.rect();
    let (viewport_x, viewport_y, viewport_width, viewport_height) =
        widgets::find(&ui.app, "develop.viewport")
            .expect("viewport")
            .rect();
    assert!(x > viewport_x && x + width < viewport_x + viewport_width);
    assert!(y > viewport_y && y + height < viewport_y + viewport_height);
    ui.snapshot("loupe-3-develop-toast");
    let duration = app.global::<crate::LibraryMetrics>().get_toast_duration();
    ui.wait(u64::try_from(duration).expect("duration") / 2);
    ui.render();
    ui.key('5');
    assert_eq!(cull.get_toast(), "5 Stars");
    ui.wait(u64::try_from(duration).expect("duration") / 2 + 50);
    ui.render();
    assert!(cull.get_toast_visible(), "a later toast restarts the time");
    ui.wait(u64::try_from(duration).expect("duration"));
    ui.render();
    assert!(!cull.get_toast_visible());
    assert!(widgets::find(&ui.app, "develop.cull_toast").is_err());
    // E brings the photo back into the Loupe, where the chip shows.
    ui.key('e');
    ui.render();
    let chip = widgets::find(&ui.app, "cull.status").expect("chip");
    assert_eq!(chip.label.as_deref(), Some("Unflagged, 5 stars"));

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Pumps Develop until the open photo settles, checking at every tick
/// that its stand-in stays until a complete frame replaces it (#196).
/// Returns how the hand-over went.
fn watch_handover(ui: &Harness, stage: &str) -> develop::Handover {
    assert!(ui.app.get_standin_visible(), "{stage}: a stand-in at once");
    assert!(ui.app.get_frame_held(), "{stage}: the frame waits under it");
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        ui.editor.develop.pump();
        slint::platform::update_timers_and_animations();
        assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
        let report = ui.editor.develop.render_report();
        let handover = report.handover;
        match handover.shown {
            None => {
                assert!(ui.app.get_standin_visible(), "{stage}: the stand-in waits");
                assert!(ui.app.get_frame_held(), "{stage}: no frame shows yet");
            }
            Some(shown) => {
                assert!(handover.over_standin, "{stage}");
                assert!(
                    !develop::is_draft(&shown),
                    "{stage}: {shown:?} replaced the stand-in incomplete"
                );
                assert!(!ui.app.get_frame_held(), "{stage}: the frame shows");
            }
        }
        if report.settled {
            return handover;
        }
        assert!(Instant::now() < deadline, "{stage}: timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Pumps until the open photo's view keeps its film outputs, or not: the
/// Loupe keeps what Develop keeps (it shares Develop's zoom and pan, #336);
/// the grid does not.
fn film_kept(ui: &Harness, stage: &str, expected: bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while ui.editor.develop.film_cache_enabled() != Some(expected) {
        assert!(
            Instant::now() < deadline,
            "{stage}: film outputs kept {:?}, not {expected}",
            ui.editor.develop.film_cache_enabled()
        );
        ui.editor.develop.pump();
        slint::platform::update_timers_and_animations();
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// #196: stepping in the Loupe (or Develop) never shows a partial frame.
/// The Loupe reads the RAW only when asked (#526), here as a zoom would.
/// The stand-in stays until the photo's first complete frame, which then
/// fades in over it for `DevelopMetrics.photo-crossfade` (a cut under Reduce
/// Motion) before the stand-in goes. Cold steps onto photos whose Fit view
/// needs tiles at this viewport (the X-Pro2 at 1:2, the K10D at 1:1), whose
/// first frames are the binned draft and then a part of the tiles. Needs a
/// GPU adapter; passes without one.
pub(super) fn a_step_shows_the_stand_in_until_the_photo_is_complete() {
    require_raw_fixtures!(@three);
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let (ui, library, workspace, ids) = loupe_library("handover");
    ui.editor.develop.start_on(compositor);
    // A large screen, where Fit needs the finer levels' tiles. Never
    // rendered from here on: the software renderer cannot draw the
    // viewport's GPU texture.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(2560.0, 1600.0));
    let token = Duration::from_millis(
        u64::try_from(
            ui.app
                .global::<crate::DevelopMetrics>()
                .get_photo_crossfade(),
        )
        .expect("ms"),
    );
    assert!(
        (Duration::from_millis(80)..=Duration::from_millis(200)).contains(&token),
        "{token:?}"
    );
    let fade = crate::motion::photo_crossfade(&ui.app);
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    let faded = |ui: &Harness, stage: &str| {
        assert_eq!(
            ui.app.get_frame_fade(),
            i64::try_from(fade.as_millis()).expect("ms"),
            "{stage}"
        );
        if !fade.is_zero() {
            assert!(ui.app.get_standin_visible(), "{stage}: under the fade");
        }
        ui.wait(u64::try_from(fade.as_millis()).expect("ms") + 20);
        slint::platform::update_timers_and_animations();
        assert!(
            !ui.app.get_standin_visible(),
            "{stage}: gone after the fade"
        );
    };

    // The X-Pro2 opens in the Loupe; Right steps on to the K10D before
    // the X-Pro2 has a frame, so both are cold.
    ui.editor
        .commands
        .execute("library.select", &serde_json::json!({ "index": 1 }))
        .expect("select");
    ui.key('e');
    assert!(crate::loupe::active(&ui.app));
    assert_eq!(open(&ui), Some(ids[1].clone()));
    assert!(ui.app.get_standin_visible() && ui.app.get_frame_held());
    ui.press_key(Key::RightArrow);
    assert_eq!(open(&ui), Some(ids[2].clone()));
    // The Loupe reads no RAW while the photo's preview shows (#526); what a
    // zoom would do, at Fit.
    ui.editor.develop.pump();
    assert!(ui.editor.develop.read_held());
    ui.editor.develop.read_now();
    let k10d = watch_handover(&ui, "K10D");
    let shown = k10d.shown.expect("shown");
    assert!(
        shown.visible_tiles > 0,
        "Fit needs tiles at this viewport: {shown:?}"
    );
    assert!(
        k10d.held > 0,
        "the binned draft and partly tiled frames waited: {k10d:?}"
    );
    faded(&ui, "K10D");

    // Back to the X-Pro2, wherever its decode has got to.
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    ui.editor.develop.read_now();
    watch_handover(&ui, "X-Pro2");
    faded(&ui, "X-Pro2");
    film_kept(&ui, "the Loupe", true);

    // Develop steps the same way.
    ui.key('d');
    assert!(!crate::loupe::active(&ui.app));
    ui.press_key(Key::LeftArrow);
    assert_eq!(open(&ui), Some(ids[0].clone()));
    watch_handover(&ui, "GFX 50R in Develop");
    faded(&ui, "GFX 50R in Develop");
    film_kept(&ui, "Develop", true);
    ui.key('g');
    assert!(
        ui.app.global::<LibraryState>().get_active(),
        "G shows the grid"
    );
    film_kept(&ui, "the grid", false);

    ui.editor.develop.shutdown();
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Loupe on a 13" MacBook (1440x900 less the title bar): the photo,
/// the Info panel and the filmstrip fit, every info row shows, and the
/// Loupe keeps its own panels apart from Develop's (#106, #160).
pub(super) fn the_loupe_fits_a_13_inch_screen_and_keeps_its_own_panels() {
    require_raw_fixtures!(@three);
    use crate::control::widgets;

    let (mut ui, library, workspace, _) = loupe_library("fit");
    let app = ui.app.clone_strong();
    let layout_state = app.global::<LayoutState>();
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();

    ui.key('e');
    ui.render();
    assert_eq!(layout::View::of(&app), layout::View::Loupe);
    ui.snapshot("loupe-4-info-panel");
    let commands = Rc::clone(&ui.editor.commands);
    for theme in ["warm", "graphite"] {
        commands
            .execute("appearance.theme", &serde_json::json!({ "name": theme }))
            .expect("theme");
        ui.snapshot(&format!("loupe-5-{theme}"));
    }
    // The software renderer draws into a buffer of the harness size, so the
    // 13" layout is measured without drawing it.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    let (panel_x, panel_y, panel_width, panel_height) = rect(&ui, "info");
    assert!(
        (panel_x + panel_width - 1440.0).abs() < 1.0,
        "at the right edge"
    );
    assert!(panel_y + panel_height <= 891.0 + 0.5);
    let panel_width_token = app.global::<Metrics>().get_panel_width();
    assert!(
        (panel_width - panel_width_token).abs() < 1.0,
        "{panel_width}"
    );
    let (viewport_x, _, viewport_width, viewport_height) = rect(&ui, "develop.viewport");
    assert!(viewport_x.abs() < 1.0);
    assert!(
        (viewport_x + viewport_width - panel_x).abs() < 1.0,
        "side by side"
    );
    assert!(
        viewport_height > 500.0,
        "the photo is large: {viewport_height}"
    );
    let (_, filmstrip_y, filmstrip_width, filmstrip_height) = rect(&ui, "filmstrip");
    assert!(filmstrip_y + filmstrip_height <= 891.0 + 0.5);
    assert!((filmstrip_width - viewport_width).abs() < 1.0);
    let rows = app.global::<InfoState>().get_rows().row_count();
    assert!(rows >= 5, "{rows} info rows");
    let (x, y, width, height) = rect(&ui, "info.rows");
    assert!(x >= panel_x && x + width <= panel_x + panel_width + 0.5);
    assert!(y + height <= panel_y + panel_height + 0.5, "the rows show");
    for id in ["mode.library", "mode.loupe", "mode.develop"] {
        let (x, _, width, _) = rect(&ui, id);
        assert!(x + width <= 1440.0, "{id}");
    }
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));

    // Tab hides the Info panel in the Loupe only; Develop keeps its panel.
    ui.press_key(Key::Tab);
    ui.render();
    assert!(!layout_state.get_side_panel());
    assert!(!shown(&ui, "info"));
    let (_, _, wide, _) = rect(&ui, "develop.viewport");
    assert!(
        (wide - WIDTH as f32).abs() < 1.0,
        "the photo takes the width"
    );
    ui.key('d');
    ui.render();
    assert!(layout_state.get_side_panel(), "Develop's own");
    assert!(shown(&ui, "slider.light.exposure"));
    ui.key('e');
    ui.render();
    assert!(!layout_state.get_side_panel(), "remembered for the Loupe");
    ui.press_key(Key::Tab);
    ui.render();
    assert!(shown(&ui, "info"));
    // Shift-I (View ▸ Show Info Panel; I in the grid, #317) toggles the
    // same panel, and the grid keeps its own Info panel's choice (hidden
    // by default).
    assert!(layout_state.get_info());
    assert!(commands.is_enabled("view.info"));
    ui.shortcut(&[Key::Shift], 'I');
    ui.render();
    assert!(!shown(&ui, "info"));
    assert!(!layout_state.get_side_panel() && !layout_state.get_info());
    ui.shortcut(&[Key::Shift], 'I');
    ui.render();
    assert!(shown(&ui, "info") && layout_state.get_side_panel());
    ui.key('g');
    ui.render();
    assert!(!layout_state.get_info(), "the grid's Info starts hidden");
    assert!(!shown(&ui, "info"));
    ui.key('i');
    ui.render();
    assert!(shown(&ui, "info"), "the grid's Info panel");
    ui.key('e');
    ui.render();
    assert!(shown(&ui, "info") && layout_state.get_side_panel());
    ui.key('g');
    ui.key('i');
    ui.key('e');
    ui.render();
    // Shift+Tab hides every panel, Shift+Tab brings them back.
    ui.shortcut(&[Key::Shift], Key::Tab.into());
    ui.render();
    assert!(!shown(&ui, "info") && !shown(&ui, "filmstrip"));
    assert!(!layout_state.get_header());
    ui.shortcut(&[Key::Shift], Key::Tab.into());
    ui.render();
    assert!(shown(&ui, "info") && shown(&ui, "filmstrip"));

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(loupe_checks;
    the_loupe_is_entered_and_left_from_every_view,
    the_loupe_culls_and_steps_in_the_grids_order,
    a_step_shows_the_stand_in_until_the_photo_is_complete,
    the_loupe_fits_a_13_inch_screen_and_keeps_its_own_panels,
);
