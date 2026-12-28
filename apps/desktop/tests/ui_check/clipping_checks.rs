use super::*;

/// The clipping overlay (#144): J, View ▸ Show Clipping and
/// `view.clipping` toggle both sides; a histogram triangle's click toggles
/// its side and hovering it shows that side meanwhile. The menu's check
/// mark and the triangles follow however it was set, it stays on from
/// photo to photo, and it is never an edit.
pub(super) fn j_the_view_menu_and_the_histogram_triangles_toggle_the_clipping_overlay() {
    use crate::control::widgets;
    use i_slint_core::window::WindowInner;
    use viewport_renderer::ClippingOverlay;

    let workspace =
        std::env::temp_dir().join(format!("desktop-clipping-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let app = ui.app.clone_strong();
    let state = app.global::<HistogramState>();
    let highlights = ClippingOverlay {
        highlights: true,
        shadows: false,
    };
    let sides = |ui: &Harness| ui.editor.develop.clipping();
    let shown = |ui: &Harness| ui.editor.develop.shown_clipping();
    let triangles = |ui: &mut Harness| {
        ui.render();
        (
            widget_checked(ui, "develop.histogram.highlights"),
            widget_checked(ui, "develop.histogram.shadows"),
        )
    };
    const TITLE: &str = "Show Clipping  (J)";
    let checked = |ui: &mut Harness| {
        let (_, checked) = menu_item(ui, "View", TITLE);
        WindowInner::from_pub(ui.app.window()).close_all_popups();
        ui.render();
        checked
    };
    let choose = |ui: &mut Harness| {
        let (at, _) = menu_item(ui, "View", TITLE);
        ui.click(at.x, at.y);
        ui.render();
    };
    let steps = ui.steps().0;
    assert_eq!(sides(&ui), ClippingOverlay::OFF);
    assert!(!checked(&mut ui));

    ui.key('j');
    assert_eq!(sides(&ui), ClippingOverlay::BOTH, "J shows both sides");
    assert!(state.get_show_highlights() && state.get_show_shadows());
    assert_eq!(triangles(&mut ui), (true, true));
    assert!(checked(&mut ui));
    ui.key('j');
    assert_eq!(sides(&ui), ClippingOverlay::OFF);
    assert_eq!(triangles(&mut ui), (false, false));
    assert!(!checked(&mut ui));

    choose(&mut ui);
    assert_eq!(sides(&ui), ClippingOverlay::BOTH, "the View menu");
    assert!(checked(&mut ui));
    choose(&mut ui);
    assert_eq!(sides(&ui), ClippingOverlay::OFF);
    assert!(!checked(&mut ui));

    // A triangle's click: its side only.
    click_widget(&mut ui, "develop.histogram.highlights");
    assert_eq!(sides(&ui), highlights);
    assert_eq!(triangles(&mut ui), (true, false));
    assert!(checked(&mut ui), "one side checks the menu item");
    click_widget(&mut ui, "develop.histogram.shadows");
    assert_eq!(sides(&ui), ClippingOverlay::BOTH);
    ui.key('j');
    assert_eq!(sides(&ui), ClippingOverlay::OFF, "J hides any side");
    let run = |ui: &Harness, params: &str| {
        ui.app
            .global::<Commands>()
            .invoke_run("view.clipping".into(), params.into());
    };
    run(&ui, r#"{"shown":true,"side":"highlights"}"#);
    assert_eq!(sides(&ui), highlights);
    run(&ui, r#"{"shown":false}"#);
    assert_eq!(sides(&ui), ClippingOverlay::OFF);

    // Hovering a triangle shows its side until the pointer leaves.
    let at = widgets::find(&ui.app, "develop.histogram.shadows")
        .expect("triangle")
        .point(0.5, 0.5);
    let away = LogicalPosition::new(at.x - 120.0, at.y + 200.0);
    ui.dispatch(WindowEvent::PointerMoved { position: away });
    ui.render();
    assert_eq!(shown(&ui), ClippingOverlay::OFF);
    ui.dispatch(WindowEvent::PointerMoved { position: at });
    ui.render();
    assert_eq!(sides(&ui), ClippingOverlay::OFF, "a hover toggles nothing");
    assert!(shown(&ui).shadows && !shown(&ui).highlights);
    assert!(state.get_show_shadows());
    assert!(!checked(&mut ui), "a hover does not check the menu item");
    ui.dispatch(WindowEvent::PointerMoved { position: away });
    ui.render();
    assert_eq!(shown(&ui), ClippingOverlay::OFF, "left");
    assert!(!state.get_show_shadows());

    // Collapsing the histogram hides the triangles; the overlay is a view
    // mode of its own.
    ui.key('j');
    run(&ui, "");
    assert_eq!(sides(&ui), ClippingOverlay::OFF, "no parameters toggle");
    ui.key('j');
    let collapse = |ui: &mut Harness, collapsed: bool| {
        ui.app
            .global::<LayoutState>()
            .set_collapsed(Rc::new(slint::VecModel::from(vec![collapsed])).into());
        ui.render();
    };
    collapse(&mut ui, true);
    assert!(widgets::find(&ui.app, "develop.histogram.highlights").is_err());
    assert_eq!(sides(&ui), ClippingOverlay::BOTH);
    collapse(&mut ui, false);
    assert_eq!(triangles(&mut ui), (true, true));

    // Kept from photo to photo, and never a step.
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    assert_eq!(sides(&ui), ClippingOverlay::BOTH);
    assert!(checked(&mut ui));
    assert_eq!(ui.steps().0, steps, "the overlay is not an edit");
    ui.key('j');
    let _ = std::fs::remove_dir_all(&workspace);
}

/// An exposure drag to +3 EV on a real photo (#144): the histogram of the
/// viewport frame updates while the slider moves, with no source, linear
/// or spatial rerun, and its highlight triangle lights up in every
/// channel; J then lays the overlay over the photo, still with no rerun.
/// Runs the develop pool on a headless GPU adapter; passes without one.
pub(super) fn an_exposure_drag_to_plus_three_shows_highlight_clipping() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use crate::control::widgets;
    use viewport_renderer::ClippingOverlay;

    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    if !compositor.has_histogram() {
        eprintln!("no compute shaders; skipping");
        return;
    }
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    let workspace =
        std::env::temp_dir().join(format!("desktop-histogram-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let mut ui = Harness::start(&workspace.join("catalog.sqlite3"));
    let capture = std::env::var_os("LYSARKIV_UI_SNAPSHOT")
        .or_else(|| std::env::var_os("PHOTO_WORKFLOW_UI_SNAPSHOT"))
        .is_some();
    if capture {
        ui.set_scale(2.0);
    }
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.app.global::<LibraryState>().set_active(false);
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    let settle = |ui: &Harness, stage: &str| {
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            let report = ui.editor.develop.render_report();
            if report.settled && ui.editor.develop.histogram().is_some() {
                return;
            }
            assert!(Instant::now() < deadline, "{stage}: did not settle");
            assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
            ui.editor.develop.pump();
            slint::platform::update_timers_and_animations();
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    settle(&ui, "open");
    let app = ui.app.clone_strong();
    let state = app.global::<HistogramState>();
    assert!(state.get_ready(), "the panel draws the histogram");
    let before = ui.editor.develop.histogram().expect("histogram");
    assert!(before.histogram.pixels() > 0);
    if capture {
        // The software renderer draws the panel, not the GPU photo texture.
        app.set_viewport_texture(slint::Image::default());
        layout::install(
            &ui.app,
            &ui.editor.commands,
            Some(&workspace.join("catalog.sqlite3")),
            || {},
        );
        let commands = Rc::clone(&ui.editor.commands);
        for theme in crate::appearance::Theme::ALL {
            commands
                .execute(
                    "appearance.theme",
                    &serde_json::json!({"name": theme.name()}),
                )
                .unwrap();
            for mode in ["colour", "luminance", "parade"] {
                commands
                    .execute("develop.histogram_type", &serde_json::json!({"type": mode}))
                    .unwrap();
                ui.snapshot(&format!("{}-{mode}", theme.name()));
            }
        }
        commands
            .execute("appearance.theme", &serde_json::json!({"name":"graphite"}))
            .unwrap();
        commands
            .execute(
                "develop.histogram_type",
                &serde_json::json!({"type":"colour"}),
            )
            .unwrap();
        ui.render();
    }
    let runs = |ui: &Harness| ui.editor.develop.render_report().stats.expect("stats").runs;
    let start = runs(&ui);

    // Wait for a fresh GPU readback after each change while the pointer is held.
    let slider = widgets::find(&ui.app, "slider.light.exposure").expect("Exposure");
    let from = slider.point(0.5, 0.5);
    ui.press(from.x, from.y);
    let mut serial = before.serial;
    let mut updates = 0;
    let mut drag_times = Vec::new();
    let mut slowest_histogram = Duration::ZERO;
    let mut x = from.x;
    while ui.live_exposure() < 3.0 {
        let previous_exposure = ui.live_exposure();
        assert!(
            x < from.x + 400.0,
            "Exposure stopped at {}",
            previous_exposure
        );
        x += 4.0;
        ui.wait(16);
        let moved = Instant::now();
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, from.y),
        });
        slint::platform::update_timers_and_animations();
        let exposure = ui.live_exposure();
        if exposure == previous_exposure {
            continue;
        }

        let mut active_time = moved.elapsed();
        loop {
            let pump_started = Instant::now();
            ui.editor.develop.pump();
            active_time += pump_started.elapsed();
            assert_eq!(
                *ui.editor.fatal_error.borrow(),
                None,
                "drag at {exposure} EV"
            );
            if let Some(frame) = ui.editor.develop.histogram()
                && frame.serial > serial
            {
                serial = frame.serial;
                updates += 1;
                break;
            }
            assert!(
                moved.elapsed() < Duration::from_secs(5),
                "no fresh histogram at {exposure} EV while dragging (last serial {serial})"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        if capture {
            slowest_histogram = slowest_histogram.max(moved.elapsed());
            let paint_started = Instant::now();
            app.set_viewport_texture(slint::Image::default());
            ui.render();
            drag_times.push((active_time + paint_started.elapsed()).as_micros());
        }
    }
    let during = runs(&ui);
    assert!(
        updates >= 5,
        "the histogram follows the drag live: {updates} fresh histograms"
    );
    if capture {
        drag_times.sort_unstable();
        eprintln!(
            "Retina drag with offscreen painting: {} steps, median {} us, p95 {} us, {} histogram runs, longest move-to-histogram {} ms",
            drag_times.len(),
            drag_times[drag_times.len() / 2],
            drag_times[drag_times.len() * 95 / 100],
            during.histogram - start.histogram,
            slowest_histogram.as_millis(),
        );
    }
    ui.release(x, from.y);
    assert_eq!(
        (during.source, during.linear, during.spatial),
        (start.source, start.linear, start.spatial),
        "a histogram per frame reruns no stage"
    );
    assert!(during.histogram > start.histogram + 5, "{during:?}");
    settle(&ui, "drag");
    let clipped = ui.editor.develop.histogram().expect("histogram");
    assert!(ui.live_exposure() >= 3.0);
    let highlights = clipped.histogram.highlights();
    assert!(
        highlights.iter().all(|&count| count > 0),
        "+3 EV clips red, green and blue: {highlights:?}"
    );
    assert!(state.get_highlights_clipped());
    assert_eq!(
        state.get_highlights_color(),
        slint::Color::from_rgb_u8(255, 255, 255),
        "all three clip: white"
    );
    let label = widgets::find(&ui.app, "develop.histogram.highlights")
        .expect("triangle")
        .to_json()["label"]
        .clone();
    assert!(
        label.as_str().is_some_and(|label| label.contains("red")
            && label.contains("green")
            && label.contains("blue")),
        "{label}"
    );
    assert!(clipped.histogram.means()[3] > before.histogram.means()[3] + 30.0);

    // J: the overlay over the photo, a final pass only.
    let runs_before = runs(&ui);
    ui.key('j');
    assert_eq!(ui.editor.develop.shown_clipping(), ClippingOverlay::BOTH);
    settle(&ui, "overlay");
    let after = runs(&ui);
    assert_eq!(
        (after.source, after.linear, after.spatial),
        (runs_before.source, runs_before.linear, runs_before.spatial)
    );
    assert!(after.final_pass > runs_before.final_pass, "composed again");
    assert_eq!(
        ui.editor.develop.histogram().expect("histogram").histogram,
        clipped.histogram,
        "the histogram reads the photo under the overlay"
    );
    ui.key('j');
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(clipping_checks;
    j_the_view_menu_and_the_histogram_triangles_toggle_the_clipping_overlay,
    an_exposure_drag_to_plus_three_shows_highlight_clipping,
);
