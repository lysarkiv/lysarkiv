use super::*;
use serde_json::json;

/// Both run in one test, in turn: the second installs the build's film
/// stage, which is global, and the first checks the panel without one.
#[test]
fn film_pack_selection_edits_missing_data_and_stock_previews() {
    let Some(starter) = std::env::var_os("LYSARKIV_FILM_PACK")
        .or_else(|| std::env::var_os("PHOTO_WORKFLOW_FILM_PACK"))
    else {
        assert_ne!(
            std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref(),
            Ok("1"),
            "set PHOTO_WORKFLOW_FILM_PACK to the starter pack ZIP"
        );
        eprintln!("Skipping Film UI check: set PHOTO_WORKFLOW_FILM_PACK to the starter pack ZIP.");
        return;
    };
    pack_selection_edits_and_missing_data(Path::new(&starter));
    // A thread of its own: each thread has one headless window.
    std::thread::scope(|scope| {
        scope
            .spawn(|| stock_previews_render_from_the_open_photo(Path::new(&starter)))
            .join()
            .expect("the stock previews check");
    });
}

fn pack_selection_edits_and_missing_data(starter: &Path) {
    let workspace = tempfile::tempdir().expect("Film UI workspace");
    let root = workspace.path();
    let zip = root.join("starter-1.0.0.zip");
    std::fs::copy(starter, &zip).expect("copy starter pack");
    let source = root.join("photo.pef");
    std::fs::write(&source, b"raw").expect("photo");
    let catalog = root.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor.set_data_root(Some(root));
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params).expect(id);
    run("film.pack.install", json!({"path": zip}));

    let app = ui.app.clone_strong();
    let film = app.global::<FilmState>();
    assert_eq!(film.get_packs().row_count(), 1);
    assert_eq!(film.get_stocks().row_count(), 9);
    let stock_index = |name: &str| {
        film.get_stocks()
            .iter()
            .position(|item| item == name)
            .expect(name)
    };
    let stock_id = |name: &str| {
        film.get_stock_ids()
            .row_data(stock_index(name))
            .expect(name)
            .to_string()
    };
    assert!(stock_index("Colour negative") < stock_index("Kodak Portra 400"));
    assert!(stock_index("B&W negative") < stock_index("Kodak Double-X Negative Film 5222"));
    assert!(stock_index("Slide") < stock_index("Fujifilm Provia 100F"));
    run(
        "develop.panel.show",
        json!({"section": "film", "shown": false}),
    );
    assert!(
        !app.get_sections()
            .iter()
            .any(|span| span.heading_id == "film")
    );
    run(
        "develop.panel.show",
        json!({"section": "film", "shown": true}),
    );
    run("develop.panel.move", json!({"section": "film", "to": 0}));
    assert_eq!(app.get_sections().row_data(0).unwrap().heading_id, "film");
    let heading = scroll_panel_to(&mut ui, "develop.section.film");
    assert_eq!(heading.label.as_deref(), Some("FILM"));
    assert!(!widget_checked(&ui, "develop.switch.film"));
    assert_eq!(
        crate::control::widgets::find(&app, "develop.switch.film")
            .unwrap()
            .to_json()["enabled"],
        false
    );
    click_widget(&mut ui, "develop.section.film");
    scroll_panel_to(&mut ui, "develop.film.stock");
    assert!(!film.get_previews_open());
    click_widget(&mut ui, "develop.film.previews");
    assert!(layout::Layout::read(&catalog).expanded("film_previews"));
    click_widget(&mut ui, "develop.film.previews");
    assert!(!layout::Layout::read(&catalog).expanded("film_previews"));
    click_widget(&mut ui, "develop.film.stock");
    click_widget(
        &mut ui,
        &format!("develop.film.stock.{}", stock_index("Slide")),
    );
    click_widget(
        &mut ui,
        &format!("develop.film.stock.{}", stock_index("Fujifilm Provia 100F")),
    );
    let editor = Rc::clone(&ui.editor);
    let committed = || editor.edits.borrow().document().committed().clone();
    assert!(committed().adjustments.film.unwrap().paper.is_none());
    assert_eq!(film.get_route(), "Fujifilm Provia 100F → scanned");
    run(
        "develop.film.stock",
        json!({"sha256": stock_id("Kodak Double-X Negative Film 5222")}),
    );
    assert_eq!(
        committed().adjustments.film.unwrap().paper.unwrap().name,
        "Kodak Print Film 2302"
    );
    let portra = stock_id("Kodak Portra 400");
    run("develop.film.stock", json!({"sha256": portra}));
    run(
        "develop.film.set",
        json!({"exposure_ev": 0.75, "diffusion": 30}),
    );
    let settings = committed();
    let look = settings.adjustments.film.as_ref().expect("Film recipe");
    assert_eq!(look.stock.sha256, portra);
    assert!(
        look.paper
            .as_ref()
            .expect("usual paper")
            .name
            .contains("Endura")
    );
    assert_ne!(look.neutral_filters, Some([0.0, 50.0, 50.0]));
    assert_eq!(look.exposure_ev, 0.75);
    assert_eq!(look.diffusion, 30.0);
    assert!(
        film.get_controls()
            .iter()
            .any(|row| row.id == "diffusion" && row.adjustable && row.value == 30.0)
    );
    assert!(film.get_status().contains("not available"));
    assert!(film.get_look_credit().contains("Licence not confirmed"));
    assert_eq!(
        film.get_route(),
        "Kodak Portra 400 → printed on Kodak Professional Portra Endura"
    );

    // Live values (a slider drag) show without a step; the next call
    // without `live` records one.
    let steps = || editor.edits.borrow().document().history().len();
    let before = steps();
    run(
        "develop.film.set",
        json!({"exposure_ev": 1.25, "live": true}),
    );
    run(
        "develop.film.set",
        json!({"exposure_ev": 1.5, "live": true}),
    );
    let live = editor.edits.borrow().document().live().clone();
    assert_eq!(live.adjustments.film.unwrap().exposure_ev, 1.5);
    assert_eq!((committed(), steps()), (settings.clone(), before));
    run("develop.film.set", json!({"exposure_ev": 1.5}));
    assert_eq!(committed().adjustments.film.unwrap().exposure_ev, 1.5);
    assert_eq!(steps(), before + 1, "one step for the drag");
    run("edit.undo", json!({}));
    assert_eq!(committed(), settings);

    assert!(widget_checked(&ui, "develop.switch.film"));
    click_widget(&mut ui, "develop.switch.film");
    let off = committed();
    assert!(!off.adjustments.film.unwrap().enabled);
    assert!(!film.get_enabled());
    run("edit.undo", json!({}));
    assert_eq!(committed(), settings);

    let resolver = ui.editor.films.borrow().clone();
    let profile = resolver.resolve(&portra).expect("installed profile");
    let standalone = root.join("portra.json");
    let standalone_table = root.join("table.npy");
    let table = resolver
        .resolve(&look.table.sha256)
        .expect("installed table");
    std::fs::copy(&table, &standalone_table).expect("copy table");
    std::fs::copy(
        table.with_extension("toml"),
        standalone_table.with_extension("toml"),
    )
    .expect("copy table descriptor");
    std::fs::copy(profile, &standalone).expect("copy profile");
    run("film.pack.remove", json!({"id": "starter-1.0.0"}));
    assert!(resolver.resolve(&portra).is_none());
    assert!(film.get_status().contains("not installed"));
    assert!(film.get_missing());
    assert_eq!(committed(), settings, "removal doesn't erase a recipe");

    run("film.file.add", json!({"path": standalone}));
    assert!(resolver.resolve(&portra).is_some());
    assert!(resolver.film_credits()[0].files[0].contains("Licence not confirmed"));
    run("film.file.add", json!({"path": standalone_table}));
    assert!(resolver.resolve(&look.table.sha256).is_some());
    let folder_root = root.join("extract");
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
    archive.extract(&folder_root).unwrap();
    let folder = folder_root.join("starter-1.0.0");
    let profile = folder.join("profiles/kodak_portra_400.json");
    let original = std::fs::read(&profile).unwrap();
    std::fs::write(&profile, b"tampered").unwrap();
    let error = commands
        .execute("film.pack.install", &json!({"path": folder}))
        .unwrap_err();
    assert!(error.to_string().contains("wrong SHA-256"));
    assert!(!root.join("Film/starter-1.0.0").exists());
    std::fs::write(profile, original).unwrap();
    run("film.pack.install", json!({"path": folder}));
    assert!(film.get_status().contains("not available"));
    assert_eq!(committed(), settings);
    let reopened = film::store::FilmStore::in_dir(root);
    assert_eq!(
        reopened.resolve(&portra),
        resolver.resolve(&portra),
        "the installed store can be opened again without the source files"
    );
}

/// The Film panel's previews (#481): each stock on the open photo, from
/// Develop's decoded mosaic once its preview has settled; new ones for new
/// edits, a stale job stopped, the clicked stock's look as its preview
/// showed it, back after a trip to the grid, new ones for new film
/// data, none while the panel is closed. Runs the
/// develop pool on a headless GPU adapter and passes without one.
fn stock_previews_render_from_the_open_photo(starter: &Path) {
    use render_core::film_stage::FilmAdapter;

    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping the stock previews");
        return;
    };
    let workspace = tempfile::tempdir().expect("Film previews workspace");
    let root = workspace.path();
    let zip = root.join("starter-1.0.0.zip");
    std::fs::copy(starter, &zip).expect("copy starter pack");
    let catalog = root.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    ui.editor.develop.start_on(compositor);
    ui.app.global::<LibraryState>().set_active(false);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor.set_data_root(Some(root));
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params).expect(id);
    run("film.pack.install", json!({"path": zip}));
    // The app's stage reads the store `use_store` names, which other checks
    // running at the same time also set; this one reads its own.
    let store = ui.editor.films.borrow().clone();
    render_core::film_stage::install(Arc::new(FilmAdapter::new(move |sha256| {
        store.resolve(sha256)
    })));

    let inspect = |ui: &Harness| film::previews::inspect(&ui.editor.film_previews);
    // Opened before the photo: the headless renderer cannot draw the GPU
    // frame of a settled photo, so nothing below draws the window.
    scroll_panel_to(&mut ui, "develop.section.film");
    click_widget(&mut ui, "develop.section.film");
    assert_eq!(inspect(&ui)["stocks"], json!([]), "no photo: no previews");
    assert_eq!(inspect(&ui)["busy"], false);

    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    let pump = |ui: &mut Harness, what: &str, done: &dyn Fn(&Harness) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(300);
        while !done(ui) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            assert_eq!(*ui.editor.fatal_error.borrow(), None);
            ui.editor.develop.pump();
            // The headless clock moves only when told: the previews' timer.
            ui.wait(10);
            slint::platform::update_timers_and_animations();
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    pump(&mut ui, "the photo to open", &|ui| {
        ui.editor.develop.render_report().opened && ui.app.get_controls_enabled()
    });
    assert_eq!(inspect(&ui)["stocks"], json!([]), "previews off by default");
    assert_eq!(inspect(&ui)["rendered"], 0);
    run(
        "develop.section",
        json!({"section": "film_previews", "expanded": true}),
    );
    let all_ready = |ui: &Harness| {
        let previews = inspect(ui);
        let stocks = previews["stocks"].as_array().unwrap();
        !stocks.is_empty()
            && stocks.iter().all(|stock| stock["state"] == "ready")
            && previews["busy"] == false
    };
    pump(&mut ui, "the first previews", &all_ready);
    let previews = inspect(&ui);
    assert_eq!(previews["stocks"].as_array().unwrap().len(), 5);
    assert_eq!(previews["rendered"], 5, "each stock once");
    let app = ui.app.clone_strong();
    let film = app.global::<FilmState>();
    let rows = film.get_previews();
    assert_eq!(rows.row_count(), 5);
    for cell in rows.iter() {
        let size = cell.image.size();
        assert!(
            cell.ready && size.width > 0 && size.height > 0,
            "{}",
            cell.name
        );
        assert!(size.width.max(size.height) <= film::previews::SIZE);
    }
    let first = rows.row_data(0).unwrap();
    assert!(!first.selected, "no look yet");
    let pixels = |cell: &crate::FilmPreview| {
        cell.image
            .to_rgb8()
            .expect("RGB preview")
            .as_bytes()
            .to_vec()
    };
    let before = pixels(&first);
    let other_before = pixels(&rows.row_data(1).unwrap());

    // Choosing a stock is an edit: every preview is made again for it, and
    // the chosen one is marked. A further edit while they render stops
    // that job before its next stock.
    run(
        "develop.film.stock",
        json!({"sha256": first.id.to_string()}),
    );
    pump(&mut ui, "a preview job", &|ui| {
        inspect(ui)["running"] == true
    });
    let cancelled = inspect(&ui)["cancelled"].as_u64().unwrap();
    run(
        "develop.section",
        json!({"section": "film_previews", "expanded": false}),
    );
    pump(&mut ui, "the hidden previews", &|ui| {
        inspect(ui)["stocks"] == json!([]) && inspect(ui)["busy"] == false
    });
    assert!(inspect(&ui)["cancelled"].as_u64().unwrap() > cancelled);
    run(
        "develop.section",
        json!({"section": "film_previews", "expanded": true}),
    );
    pump(&mut ui, "a resumed preview job", &|ui| {
        inspect(ui)["running"] == true
    });
    let cancelled = inspect(&ui)["cancelled"].as_u64().unwrap();
    run(
        "develop.film.set",
        json!({"exposure_ev": 1.0, "grain_amount": 0.0}),
    );
    pump(&mut ui, "the edited previews", &all_ready);
    let previews = inspect(&ui);
    assert!(previews["cancelled"].as_u64().unwrap() > cancelled);
    assert!(previews["rendered"].as_u64().unwrap() >= 10);
    let chosen = film.get_previews().row_data(0).unwrap();
    assert!(chosen.selected && chosen.id == first.id);
    assert_ne!(pixels(&chosen), before, "+1 EV shows in its preview");
    let other = film.get_previews().row_data(1).unwrap();
    assert!(!other.selected);
    assert_ne!(pixels(&other), other_before, "and in the other stocks'");

    // Clicking another stock's preview (which runs develop.film.stock with
    // its id) applies the look that preview showed: the current settings
    // and table on that stock. Without grain, it renders the same pixels.
    let live = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .film
            .clone()
    };
    let stock = ui
        .editor
        .films
        .borrow()
        .choices(film::store::Choice::Stock)
        .into_iter()
        .find(|stock| *stock.sha256 == *other.id)
        .expect("the other stock");
    let shown = film::previews::preview_look(&ui.editor.films.borrow(), live(&ui).as_ref(), &stock)
        .expect("the other stock's preview look");
    let rendered = inspect(&ui)["rendered"].as_u64().unwrap();
    run(
        "develop.film.stock",
        json!({"sha256": other.id.to_string()}),
    );
    let look = live(&ui).expect("the clicked stock's look");
    assert_eq!(look, shown);
    assert_eq!((look.exposure_ev, look.grain_amount), (1.0, 0.0));
    pump(&mut ui, "the previews on the clicked stock", &|ui| {
        inspect(ui)["rendered"].as_u64().unwrap() > rendered && all_ready(ui)
    });
    let clicked = film.get_previews().row_data(1).unwrap();
    assert!(clicked.selected && clicked.id == other.id);
    assert_eq!(pixels(&clicked), pixels(&other), "as its preview showed");

    // Undoing the three edits brings back the first previews from the cache.
    let rendered = inspect(&ui)["rendered"].clone();
    for _ in 0..3 {
        run("edit.undo", json!({}));
    }
    let none_selected = |ui: &Harness| {
        let previews = inspect(ui);
        let stocks = previews["stocks"].as_array().unwrap();
        stocks.iter().all(|stock| stock["selected"] == false)
    };
    pump(&mut ui, "the cached previews", &|ui| {
        none_selected(ui) && all_ready(ui)
    });
    assert_eq!(inspect(&ui)["rendered"], rendered, "from the cache");
    assert_eq!(pixels(&film.get_previews().row_data(0).unwrap()), before);

    // A Film slider shows on the photo while it is dragged: each step goes
    // to Develop as live input (rendered as a draft film), the previews
    // wait, and the release records one step.
    run(
        "develop.film.stock",
        json!({"sha256": first.id.to_string()}),
    );
    run("develop.panel.move", json!({"section": "film", "to": 0}));
    pump(&mut ui, "the previews on the chosen stock", &all_ready);
    let committed = |ui: &Harness| ui.editor.edits.borrow().document().committed().clone();
    let steps = |ui: &Harness| ui.editor.edits.borrow().document().history().len();
    let rendering = |ui: &Harness| ui.editor.develop.edits().film;
    // The frame the main view shows (its edit revision) and its quality,
    // once the newest request is on screen.
    let shown_frame = |ui: &Harness, settled: bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let report = ui.editor.develop.render_report();
            if report.presented.is_some()
                && report.presented == report.current
                && (report.settled || !settled)
            {
                let quality = report.stats.and_then(|stats| stats.report);
                return (report.presented, quality.expect("composed").quality);
            }
            assert!(Instant::now() < deadline, "no frame for the edits");
            ui.editor.develop.pump();
            slint::platform::update_timers_and_animations();
            assert_eq!(*ui.editor.fatal_error.borrow(), None);
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let (frame, quality) = shown_frame(&ui, true);
    assert_eq!(quality, develop_pyramid::Quality::Settled, "settled before");
    let (settings, steps_before, look, previews_rendered) = (
        committed(&ui),
        steps(&ui),
        rendering(&ui),
        inspect(&ui)["rendered"].clone(),
    );
    assert!(look.is_some(), "the film look renders");
    const SLIDER: &str = "develop.film.diffusion";
    let at = crate::control::widgets::find(&ui.app, SLIDER)
        .expect(SLIDER)
        .point(0.5, 0.5);
    let window = ui
        .app
        .window()
        .size()
        .to_logical(ui.app.window().scale_factor());
    assert!(
        at.y > 0.0 && at.y < window.height,
        "{SLIDER} on screen at {at:?}"
    );
    drag_widget(&mut ui, SLIDER, (40.0, 0.0), |ui| {
        assert_ne!(rendering(ui), look, "the photo changes during the drag");
        // The main view shows a new frame before the release. The drag's
        // steps go to Develop as live input (nothing is recorded, below),
        // which is what marks a request as dragged.
        let (shown, _) = shown_frame(ui, false);
        assert_ne!(shown, frame, "a new frame shows during the drag");
        // A dragged step's film is a draft if it is composed within the
        // settle delay of the step (#496). Timed from just before one more
        // step, so a busy GPU that composes it later, settled, is no
        // failure; a quick one must show the draft.
        let stepped = Instant::now();
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(at.x + 36.0, at.y),
        });
        slint::platform::update_timers_and_animations();
        let (stepped_frame, quality) = shown_frame(ui, false);
        assert_ne!(stepped_frame, shown, "a frame for the step");
        if stepped.elapsed() < preview_service::develop::SETTLE_DELAY {
            assert_eq!(quality, develop_pyramid::Quality::Draft, "as a draft");
        }
        assert_eq!(committed(ui), settings, "nothing recorded yet");
        assert_eq!(steps(ui), steps_before);
        assert_eq!(
            inspect(ui)["rendered"],
            previews_rendered,
            "the previews wait"
        );
        assert_eq!(inspect(ui)["running"], false);
    });
    let dragged = committed(&ui);
    assert_ne!(dragged, settings, "the release records the drag");
    assert_eq!(steps(&ui), steps_before + 1, "as one step");
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Adjust Film"));
    assert_ne!(rendering(&ui), look);
    // Once it settles, the full render replaces the draft.
    let (_, quality) = shown_frame(&ui, true);
    assert_eq!(
        quality,
        develop_pyramid::Quality::Settled,
        "the full render"
    );
    run("edit.undo", json!({}));
    assert_eq!(committed(&ui), settings);
    assert_eq!(rendering(&ui), look);

    // A drag that loses the pointer (Cmd-Tab, a dialog) records what it
    // shows too: Slint cancels it with no button, not a release.
    ui.press(at.x, at.y);
    for step in 1..=4 {
        ui.wait(16);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(at.x + 10.0 * step as f32, at.y),
        });
        slint::platform::update_timers_and_animations();
    }
    // The undone drag is still there to redo until something is recorded.
    let can_redo = |ui: &Harness| ui.editor.edits.borrow().document().history().can_redo();
    assert_ne!(rendering(&ui), look, "the cancelled drag shows");
    assert_eq!(committed(&ui), settings, "nothing recorded yet");
    assert!(can_redo(&ui));
    ui.dispatch(WindowEvent::PointerExited);
    ui.wait(100);
    slint::platform::update_timers_and_animations();
    assert_ne!(committed(&ui), settings, "the cancel records the drag");
    assert!(!can_redo(&ui), "as a new step");
    assert_eq!(steps(&ui), steps_before + 1, "just one");
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Adjust Film"));
    run("edit.undo", json!({}));
    assert_eq!(committed(&ui), settings);
    assert_eq!(rendering(&ui), look);

    run("edit.undo", json!({}));
    pump(&mut ui, "the cached previews again", &|ui| {
        none_selected(ui) && all_ready(ui)
    });
    let rendered = inspect(&ui)["rendered"].clone();

    // New film data: what a stock renders with depends on what is
    // installed, so the previews are made again.
    run("film.pack.remove", json!({"id": "starter-1.0.0"}));
    pump(&mut ui, "no film data", &|ui| {
        inspect(ui)["stocks"] == json!([]) && inspect(ui)["busy"] == false
    });
    run("film.pack.install", json!({"path": zip}));
    pump(&mut ui, "the previews with the new data", &|ui| {
        inspect(ui)["rendered"] != rendered && all_ready(ui)
    });
    assert_eq!(
        inspect(&ui)["rendered"].as_u64().unwrap(),
        rendered.as_u64().unwrap() + 5,
        "none from before the change"
    );

    // To the Library and back to the same photo: the previews return, still
    // from the cache.
    let library = |ui: &Harness| ui.app.global::<LibraryState>().get_active();
    let controller = super::test_library(
        &ui,
        crate::library::LibraryPaths {
            catalog: root.join("catalog.sqlite3"),
            cache_dir: root.join("cache"),
        },
    );
    crate::browse::show_grid(&ui.app, &controller);
    pump(&mut ui, "the grid", &|ui| {
        library(ui) && inspect(ui)["stocks"] == json!([]) && inspect(ui)["busy"] == false
    });
    crate::browse::develop(
        &ui.app,
        &controller,
        &ui.editor,
        &source,
        develop::Surroundings::default(),
    );
    assert!(!library(&ui));
    pump(&mut ui, "the previews back in Develop", &all_ready);
    assert_eq!(
        inspect(&ui)["rendered"].as_u64().unwrap(),
        rendered.as_u64().unwrap() + 5,
        "still from the cache"
    );

    run(
        "develop.section",
        json!({"section": "film", "expanded": false}),
    );
    pump(&mut ui, "the closed panel", &|ui| {
        inspect(ui)["stocks"] == json!([]) && inspect(ui)["busy"] == false
    });
    assert_eq!(film.get_previews().row_count(), 0);
    assert!(
        film.get_previews_open(),
        "closing Film keeps the disclosure choice"
    );

    develop_settings::film::install_stage(None);
    viewport_renderer::film::install_film_renderer(None);
    ui.editor.develop.shutdown();
}
