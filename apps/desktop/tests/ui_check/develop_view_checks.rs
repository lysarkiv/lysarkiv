use super::*;

pub(super) fn develop_view_click_drag_scroll_keys_and_buttons() {
    use crate::control::widgets;

    let workspace = std::env::temp_dir().join(format!("desktop-view-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    let viewport = (
        ui.app.get_requested_texture_width() as u32,
        ui.app.get_requested_texture_height() as u32,
    );
    assert!(viewport.0 > 400 && viewport.1 > 400, "{viewport:?}");
    let host = Rc::new(ViewHost {
        app: ui.app.as_weak(),
        input: RefCell::new(ViewInput::new(1.0)),
        view: RefCell::new(Recorder {
            state: ViewState::new(IMAGE, viewport),
            anchor: None,
            motion: None,
        }),
    });
    install_input(&ui.app, Rc::clone(&host) as Rc<dyn InputHost>);
    publish_view(&ui.app, &host.state(), true);
    let assert_highlighted = |ui: &Harness, id| {
        let button = widgets::find(&ui.app, id).expect(id);
        // Sample the button padding, not the label or the surrounding zoom bar.
        let at = button.point(0.15, 0.5);
        let selected = ui.app.global::<Palette>().get_selected();
        assert_eq!(
            ui.pixel(at.x as u32, at.y as u32),
            (selected.red(), selected.green(), selected.blue()),
            "{id} is highlighted",
        );
    };
    ui.snapshot("view-1-fit-draft");
    assert!(
        ui.app
            .global::<DevelopInput>()
            .get_zoom_label()
            .starts_with("Fit ")
    );
    assert_eq!(ui.app.global::<DevelopInput>().get_active_preset(), "fit");
    assert_highlighted(&ui, "button:Fit");
    let fit_zoom = host.state().zoom();
    assert!(fit_zoom < 0.2, "{fit_zoom}");

    // A click zooms to 100 % with the clicked pixel kept under the pointer.
    let (click_x, click_y) = (220.0, 300.0);
    let before = host.state();
    ui.click(click_x, click_y);
    let anchor = host.take_anchor();
    let after = host.state();
    assert_eq!(after.zoom(), 1.0, "click = 100 %");
    // It glides for the theme's motion token, or jumps under Reduce
    // Motion (#71).
    let glide = crate::motion::zoom_ease(&ui.app);
    assert_eq!(host.take_motion(), Some(glide));
    assert!(
        close(
            before.screen_to_image(anchor),
            after.screen_to_image(anchor),
            1e-6
        ),
        "the clicked image pixel stays under the pointer"
    );
    assert_eq!(ui.app.global::<DevelopInput>().get_zoom_label(), "100%");
    assert_eq!(ui.app.global::<DevelopInput>().get_active_preset(), "full");
    assert!(ui.app.global::<DevelopInput>().get_zoomed());
    ui.snapshot("view-2-clicked-100");

    // A drag pans and never zooms; releasing it does not toggle.
    let centre = (f64::from(viewport.0) / 2.0, f64::from(viewport.1) / 2.0);
    let centre_before = host.state().screen_to_image(centre);
    ui.press(400.0, 400.0);
    for step in 1..=10 {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(400.0 - 12.0 * step as f32, 400.0 - 8.0 * step as f32),
        });
    }
    ui.release(280.0, 320.0);
    ui.wait(1_000);
    let dragged = host.state();
    assert_eq!(dragged.zoom(), 1.0, "a drag never zooms");
    assert_eq!(host.take_motion(), None);
    assert!(
        close(
            dragged.screen_to_image(centre),
            (centre_before.0 + 120.0, centre_before.1 + 80.0),
            1e-6
        ),
        "the drag panned by the pointer travel: {:?} -> {:?}",
        centre_before,
        dragged.screen_to_image(centre)
    );

    // A small wobble during a click is still a click (toggle back to Fit).
    ui.press(300.0, 300.0);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(302.0, 301.0),
    });
    ui.wait(40);
    ui.release(302.0, 301.0);
    ui.wait(1_000);
    let _ = host.take_anchor();
    assert!(host.state().is_fit(), "click at 100 % returns to Fit");

    // A two-finger drag or the wheel pans and never zooms (#119): at Fit
    // it does nothing at all.
    let scroll_at = (260.0, 280.0);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(scroll_at.0, scroll_at.1),
    });
    let scroll = |delta_x: f32, delta_y: f32| {
        ui.dispatch(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(scroll_at.0, scroll_at.1),
            delta_x,
            delta_y,
        });
    };
    let _ = host.take_motion();
    scroll(0.0, 300.0);
    assert!(host.state().is_fit(), "the wheel no longer zooms");
    assert_eq!(host.take_motion(), None, "the wheel stays direct");
    ui.click(scroll_at.0, scroll_at.1);
    let _ = host.take_anchor();
    let before = host.state().screen_to_image(centre);
    scroll(30.0, -20.0);
    let scrolled = host.state();
    assert_eq!(scrolled.zoom(), 1.0, "scrolling never zooms");
    assert!(
        close(
            scrolled.screen_to_image(centre),
            (before.0 - 30.0, before.1 + 20.0),
            1e-6
        ),
        "the image moves with the fingers: {before:?} -> {:?}",
        scrolled.screen_to_image(centre)
    );
    // Shift turns a plain wheel sideways; Cmd-scroll pans too (no
    // modifier zoom).
    let before = scrolled.screen_to_image(centre);
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    scroll(0.0, 40.0);
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::Shift.into(),
    });
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    scroll(0.0, 10.0);
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    let scrolled = host.state();
    assert_eq!(scrolled.zoom(), 1.0);
    assert!(
        close(
            scrolled.screen_to_image(centre),
            (before.0 - 40.0, before.1 - 10.0),
            1e-6
        ),
        "Shift pans sideways: {before:?} -> {:?}",
        scrolled.screen_to_image(centre)
    );
    ui.click(scroll_at.0, scroll_at.1);
    assert!(host.state().is_fit());

    // The zoom bar buttons: 100 %, 1:2, then Fit.
    click_widget(&mut ui, "button:100%");
    assert_eq!(host.state().zoom(), 1.0, "100% button");
    assert_eq!(host.take_motion(), Some(glide), "buttons glide");
    assert_eq!(ui.app.global::<DevelopInput>().get_active_preset(), "full");
    ui.snapshot("view-3-button-100");
    assert_highlighted(&ui, "button:100%");
    click_widget(&mut ui, "button:1:2");
    assert_eq!(host.state().zoom(), 0.5, "1:2 button");
    assert_eq!(ui.app.global::<DevelopInput>().get_zoom_label(), "50%");
    click_widget(&mut ui, "button:Fit");
    assert!(host.state().is_fit(), "Fit button");

    // Z toggles at the pointer to the last zoom used (#196: the Fit button
    // left 1:2), F fits, Cmd/Ctrl-1, -2 and -0 pick 100 %, 1:2 and Fit,
    // even after a slider took keyboard focus. The bare digits are star
    // ratings.
    let (slider_x, slider_y) = ui.slider_row();
    ui.click(slider_x, slider_y);
    assert_eq!(ui.steps(), (0, 0), "a click on a slider records nothing");
    let _ = host.take_motion();
    ui.key('z');
    assert_eq!(host.state().zoom(), 0.5, "Z returns to the last zoom used");
    assert_eq!(host.take_motion(), Some(glide), "Z glides");
    ui.key('f');
    assert!(host.state().is_fit(), "F fits");
    ui.shortcut(&[Key::Control], '2');
    assert_eq!(host.state().zoom(), 0.5, "Cmd-2 = 1:2");
    assert_eq!(host.take_motion(), Some(glide), "Cmd-2 glides");
    ui.shortcut(&[Key::Control], '1');
    assert_eq!(host.state().zoom(), 1.0, "Cmd-1 = 100 %");
    ui.shortcut(&[Key::Control], '0');
    assert!(host.state().is_fit(), "Cmd-0 = Fit");
    ui.key('2');
    assert!(
        host.state().is_fit(),
        "a bare digit is a rating, not a zoom"
    );
    ui.key('Z');
    assert_eq!(host.state().zoom(), 1.0, "Caps-Lock Z still toggles");
    ui.key('z');
    assert!(host.state().is_fit(), "Z returns to Fit");
    assert_eq!(ui.exposure(), 0.0, "zoom keys never edit");

    // Cmd/Ctrl-Z still reaches undo through the zoom shortcuts.
    let (x, y) = ui.slider_row();
    ui.press(x, y);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(x + 40.0, y),
    });
    ui.release(x + 40.0, y);
    assert_eq!(ui.steps(), (1, 1));
    ui.wait(2_000);
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(ui.steps(), (0, 1), "undo shortcut");
    assert!(host.state().is_fit(), "Ctrl-Z does not toggle zoom");
    ui.snapshot("view-4-after-undo");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// #71: Z, Cmd-1/2/0, the zoom bar and click-to-zoom glide on the real
/// Develop view (unless Reduce Motion is on) through views between where
/// they start and end, and land exactly where today's jump does; a second
/// Z mid-zoom heads back. The zoom bar shows where the zoom is heading.
/// Needs a GPU adapter; passes without one.
pub(super) fn animated_zooms_land_exactly_where_the_jumps_do() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use crate::control::widgets;

    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    let workspace =
        std::env::temp_dir().join(format!("desktop-zoom-ease-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let mut ui = Harness::start(&workspace.join("catalog.sqlite3"));
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.app.global::<LibraryState>().set_active(false);
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    pump_develop(&ui, "open");
    // Never rendered from here on: the software renderer cannot draw the
    // viewport's GPU texture.
    let fit = ui.editor.develop.view_states()[0].expect("view");
    pump_zoom(&ui, "settle at Fit", [Some(fit), None]);
    let token = Duration::from_millis(
        u64::try_from(ui.app.global::<crate::DevelopMetrics>().get_zoom_ease()).expect("ms"),
    );
    assert!(
        (Duration::from_millis(150)..=Duration::from_millis(250)).contains(&token),
        "{token:?}"
    );
    let gliding = !crate::motion::zoom_ease(&ui.app).is_zero();
    let app = ui.app.clone_strong();
    let input = app.global::<DevelopInput>();

    // Each gesture against the jump it replaces.
    let check = |ui: &mut Harness,
                 what: &str,
                 act: &dyn Fn(&mut Harness),
                 jump: &dyn Fn(&mut ViewState)| {
        let from = ui.editor.develop.view_states()[0].expect("view");
        let mut expected = from;
        jump(&mut expected);
        act(ui);
        let seen = pump_zoom(ui, what, [Some(expected), None]);
        let between: Vec<f64> = seen
            .iter()
            .filter_map(|views| views[0])
            .filter(|view| *view != from && *view != expected)
            .map(|view| zoom_progress(&view, &from, &expected))
            .collect();
        assert!(
            between.iter().all(|progress| (0.0..1.0).contains(progress)),
            "{what}: {between:?}"
        );
        assert!(
            between.windows(2).all(|pair| pair[0] <= pair[1]),
            "{what} eases one way: {between:?}"
        );
        if gliding {
            assert!(!between.is_empty(), "{what} glides");
        } else {
            assert!(between.is_empty(), "{what} jumps under Reduce Motion");
        }
        expected
    };
    let viewport = fit.viewport();
    let centre = (viewport.0 * 0.5, viewport.1 * 0.5);
    let full = check(&mut ui, "Z", &|ui| ui.key('z'), &|view| {
        view.toggle_at(centre)
    });
    assert_eq!(full.zoom(), 1.0);
    assert_eq!(input.get_zoom_label(), "100%");
    assert_eq!(input.get_active_preset(), "full");
    check(&mut ui, "Z back", &|ui| ui.key('z'), &|view| {
        view.toggle_at(centre)
    });
    for (letter, preset) in [
        ('2', ZoomPreset::Half),
        ('1', ZoomPreset::Full),
        ('0', ZoomPreset::Fit),
    ] {
        check(
            &mut ui,
            &format!("Cmd-{letter}"),
            &|ui| ui.shortcut(&[Key::Control], letter),
            &|view| view.apply_preset(preset),
        );
    }
    for (button, preset) in [
        ("button:100%", ZoomPreset::Full),
        ("button:1:2", ZoomPreset::Half),
        ("button:Fit", ZoomPreset::Fit),
    ] {
        check(
            &mut ui,
            button,
            &|ui| {
                let at = widgets::find(&ui.app, button)
                    .expect(button)
                    .point(0.5, 0.5);
                ui.click(at.x, at.y);
            },
            &|view| view.apply_preset(preset),
        );
    }
    assert!(ui.editor.develop.view_states()[0].unwrap().is_fit());

    // A click keeps the clicked pixel under the pointer all the way in, to
    // the last zoom used (1:2, which the Fit button left, #196).
    let (x, y, width, height) = widgets::find(&ui.app, "develop.viewport")
        .expect("viewport")
        .rect();
    let scale = f64::from(ui.app.window().scale_factor());
    let at = (x + width * 0.3, y + height * 0.4);
    let anchor = (f64::from(at.0 - x) * scale, f64::from(at.1 - y) * scale);
    let before = ui.editor.develop.view_states()[0].unwrap();
    let pixel = before.screen_to_image(anchor);
    ui.click(at.0, at.1);
    let mut clicked = before;
    clicked.toggle_to(anchor, Some(0.5));
    for views in pump_zoom(&ui, "click", [Some(clicked), None]) {
        let under = views[0].unwrap().image_to_screen(pixel);
        assert!(
            close(under, anchor, 1e-6),
            "{under:?} drifted from {anchor:?}"
        );
    }

    // Out with Z, then Z twice in quick succession: in, and back out from
    // wherever it had got to.
    let mut back = clicked;
    back.fit();
    ui.key('z');
    pump_zoom(&ui, "Z out", [Some(back), None]);
    ui.key('z');
    ui.editor.develop.pump();
    ui.key('z');
    pump_zoom(&ui, "Z, Z", [Some(back), None]);
    assert!(input.get_zoom_label().starts_with("Fit "));

    ui.editor.develop.shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A frame is drawn at the viewport size it was composed for, centred,
/// not stretched into a viewport that has since changed size (#461): Tab
/// hiding the side panel leaves the photo where it was until a frame for
/// the wider view lands. A CPU draft composed smaller still fills its size.
pub(super) fn frames_keep_their_size_when_the_viewport_changes() {
    let workspace = std::env::temp_dir().join(format!("desktop-frame-size-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let mut ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    let red = |width: u32, height: u32| {
        let mut pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(width, height);
        pixels
            .make_mut_slice()
            .fill(slint::Rgba8Pixel::new(255, 0, 0, 255));
        slint::Image::from_rgba8(pixels)
    };
    let show = |ui: &mut Harness, image: (u32, u32), frame: (u32, u32)| {
        ui.app.set_viewport_texture(red(image.0, image.1));
        ui.app.set_viewport_frame_width(frame.0 as i32);
        ui.app.set_viewport_frame_height(frame.1 as i32);
        ui.render();
    };
    let viewport = |ui: &Harness| {
        let (left, top, width, height) = crate::control::widgets::find(&ui.app, "develop.viewport")
            .expect("viewport")
            .rect();
        (left as u32, top as u32, width as u32, height as u32)
    };
    let is_red = |ui: &Harness, x: u32, y: u32| ui.pixel(x, y) == (255, 0, 0);

    assert!(ui.app.global::<LayoutState>().get_side_panel());
    let (left, top, width, height) = viewport(&ui);
    let composed = (
        ui.app.get_requested_texture_width() as u32,
        ui.app.get_requested_texture_height() as u32,
    );
    assert_eq!(composed, (width, height));
    show(&mut ui, composed, composed);
    let middle = top + height / 2;
    assert!(is_red(&ui, left + 1, middle) && is_red(&ui, left + width - 2, middle));

    // Tab: the view widens, the frame keeps its size, centred.
    ui.app.global::<LayoutState>().set_side_panel(false);
    ui.render();
    let (left, top, wide, height) = viewport(&ui);
    assert!(wide > width + 100, "{wide} vs {width}");
    assert_eq!(
        (
            ui.app.get_requested_texture_width() as u32,
            ui.app.get_requested_texture_height() as u32
        ),
        (wide, height)
    );
    let inset = left + (wide - width) / 2;
    assert!(
        !is_red(&ui, left + 1, middle),
        "not stretched to the left edge"
    );
    assert!(
        !is_red(&ui, left + wide - 2, middle),
        "nor to the right edge"
    );
    assert!(!is_red(&ui, inset - 2, middle) && is_red(&ui, inset + 2, middle));
    assert!(is_red(&ui, inset + width - 3, middle) && !is_red(&ui, inset + width + 1, middle));

    // A CPU draft for the wide view, composed at half size, fills it.
    show(&mut ui, (wide / 2, height / 2), (wide, height));
    assert!(is_red(&ui, left + 1, top + 1) && is_red(&ui, left + wide - 2, top + height - 2));

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(develop_view_checks;
    develop_view_click_drag_scroll_keys_and_buttons,
    animated_zooms_land_exactly_where_the_jumps_do,
    frames_keep_their_size_when_the_viewport_changes,
);
