use super::*;
use serde_json::json;

/// The Film panel's dropdown row of `kind`, if shown.
fn option(app: &AppWindow, kind: &str) -> Option<FilmOptionRow> {
    app.global::<FilmState>()
        .get_options()
        .iter()
        .find(|row| row.kind == kind)
}

fn multigrade_pack() -> Option<PathBuf> {
    let path = std::env::var_os("FILM_MULTIGRADE_PACK").map(PathBuf::from);
    if path.is_none() {
        assert_ne!(
            std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref(),
            Ok("1"),
            "set FILM_MULTIGRADE_PACK to the pack folder"
        );
        eprintln!("Skipping Multigrade UI check: set FILM_MULTIGRADE_PACK to the pack folder.");
    }
    path
}

#[test]
fn calibrated_paper_uses_grade_instead_of_filtration_sliders() {
    let Some(pack) = multigrade_pack() else {
        return;
    };
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let source = root.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();
    let catalog = root.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor.set_data_root(Some(root));
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params).expect(id);
    run("film.pack.install", json!({"path": Path::new(&pack)}));
    let app = ui.app.clone_strong();
    let state = app.global::<FilmState>();
    let stock = app
        .global::<FilmBrowserState>()
        .get_rows()
        .iter()
        .find(|row| !row.hash.is_empty())
        .unwrap()
        .hash;
    run("develop.film.stock", json!({"sha256": stock.as_str()}));
    run(
        "develop.panel.show",
        json!({"section": "film", "shown": true}),
    );
    run("develop.panel.move", json!({"section": "film", "to": 0}));
    let output = option(&app, "paper").expect("the Output row");
    let paper = output
        .labels
        .iter()
        .position(|name| name == "Ilford Multigrade FB Classic (B&W)")
        .unwrap();
    run(
        "develop.film.paper",
        json!({"sha256": output.ids.row_data(paper).unwrap().as_str()}),
    );
    let grades = option(&app, "grade").expect("the Grade row");
    assert_eq!(
        grades.labels.row_data(grades.selected as usize).unwrap(),
        "2 (Normal)"
    );
    // The filter sliders keep their place but can't be changed.
    let filters: Vec<_> = state
        .get_controls()
        .iter()
        .filter(|row| row.id.starts_with("filtration_"))
        .collect();
    assert_eq!(filters.len(), 2);
    assert!(filters.iter().all(|row| !row.adjustable));
    let editor = Rc::clone(&ui.editor);
    let look = || {
        editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .film
            .clone()
            .unwrap()
    };
    let before = look();
    assert_eq!(
        before.print_grade,
        Some(develop_settings::film::PrintGrade::Two)
    );
    let steps = ui.editor.edits.borrow().document().history().len();
    run("develop.film.grade", json!({"grade": "2"}));
    assert_eq!(look(), before);
    assert_eq!(ui.editor.edits.borrow().document().history().len(), steps);
    scroll_panel_to(&mut ui, "develop.section.film");
    if crate::control::widgets::find(&app, "develop.film.grade").is_err() {
        click_widget(&mut ui, "develop.section.film");
    }
    scroll_panel_to(&mut ui, "develop.film.grade");
    // An empty note takes no room (notes are not in `if` bodies): Output's
    // row has none and Grade's has one. Slider rows use the same FilmNote.
    let rect = |id: &str| crate::control::widgets::find(&app, id).expect(id).rect();
    let gap = |above: &str, below: &str| {
        let (_, top, _, height) = rect(above);
        rect(below).1 - (top + height)
    };
    let (empty, noted) = (
        gap("develop.film.paper", "develop.film.grade"),
        gap("develop.film.grade", "develop.film.table"),
    );
    assert!(empty <= 4.5, "an empty note leaves {empty} px under Output");
    assert!(
        noted > empty + 8.0,
        "Grade's note is {noted} px, Output's {empty} px"
    );
    click_widget(&mut ui, "develop.film.grade");
    click_widget(&mut ui, "develop.film.grade.6");
    assert_eq!(
        look().print_grade,
        Some(develop_settings::film::PrintGrade::Five)
    );
    assert_eq!(look().print_exposure_ev, before.print_exposure_ev);
    run("edit.undo", json!({}));
    assert_eq!(look(), before);
    run("develop.film.paper", json!({"sha256": "scan"}));
    assert!(!option(&app, "grade").expect("the Grade row").enabled);
    assert!(
        commands
            .execute("develop.film.grade", &json!({"grade": "2"}))
            .is_err()
    );
}

#[test]
fn film_development_uses_measured_times_and_follows_the_stock() {
    let Some(pack) = multigrade_pack() else {
        return;
    };
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let source = root.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();
    let catalog = root.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor.set_data_root(Some(root));
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params).expect(id);
    run("film.pack.install", json!({"path": pack}));
    let app = ui.app.clone_strong();
    let development = || option(&app, "development").expect("the Development row");
    let stock = |name: &str| {
        let row = app
            .global::<FilmBrowserState>()
            .get_rows()
            .iter()
            .find(|row| row.name == name && !row.hash.is_empty())
            .expect(name);
        run("develop.film.stock", json!({"sha256": row.hash.as_str()}));
    };
    let editor = Rc::clone(&ui.editor);
    let time = || {
        editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .film
            .as_ref()
            .unwrap()
            .development_time
    };

    stock("Kodak T-Max 400, D-76");
    assert_eq!(
        development().labels.iter().collect::<Vec<_>>(),
        ["6 min", "8 min (Normal)", "11 min"]
    );
    assert_eq!(development().selected, 1);
    assert_eq!(time(), None);
    assert!(
        commands
            .execute("develop.film.development", &json!({"minutes": "9"}))
            .is_err()
    );
    run(
        "develop.panel.show",
        json!({"section": "film", "shown": true}),
    );
    run("develop.panel.move", json!({"section": "film", "to": 0}));
    scroll_panel_to(&mut ui, "develop.section.film");
    if crate::control::widgets::find(&app, "develop.film.development").is_err() {
        click_widget(&mut ui, "develop.section.film");
    }
    scroll_panel_to(&mut ui, "develop.film.development");
    click_widget(&mut ui, "develop.film.development");
    click_widget(&mut ui, "develop.film.development.0");
    assert_eq!(time(), Some(6.0));
    run("edit.undo", json!({}));
    assert_eq!(time(), None);
    assert_eq!(development().selected, 1);
    run("edit.redo", json!({}));
    assert_eq!(time(), Some(6.0));

    stock("Kodak T-Max P3200, D-76");
    assert_eq!(time(), Some(6.0));
    assert_eq!(
        development().labels.iter().collect::<Vec<_>>(),
        ["6 min", "8 min (Normal)", "10 min", "12 min"]
    );
    stock("Kodak Plus-X 125, D-76");
    assert_eq!(time(), None);
    assert_eq!(
        development().labels.iter().collect::<Vec<_>>(),
        ["5 min", "7 min (Normal)", "11 min"]
    );
    run("develop.film.development", json!({"minutes": "7"}));
    stock("Agfa APX 100 (1995), Refinal");
    assert!(!development().enabled);
    assert_eq!(time(), None);
}

/// Both run in one test, in turn: the second installs the build's film
/// stage, which is global, and the first checks the panel without one.
#[test]
fn film_pack_selection_edits_missing_data_and_live_preview() {
    let Some(starter) = lysarkiv_env::var_os("LYSARKIV_FILM_PACK") else {
        assert_ne!(
            std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref(),
            Ok("1"),
            "set LYSARKIV_FILM_PACK to the starter pack ZIP"
        );
        eprintln!("Skipping Film UI check: set LYSARKIV_FILM_PACK to the starter pack ZIP.");
        return;
    };
    pack_selection_edits_and_missing_data(Path::new(&starter));
    // A thread of its own: each thread has one headless window.
    std::thread::scope(|scope| {
        scope
            .spawn(|| film_previews_in_the_main_view(Path::new(&starter)))
            .join()
            .expect("the Film preview check");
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
    let browser = app.global::<FilmBrowserState>();
    assert_eq!(browser.get_rows().row_count(), 6);
    let stock_index = |name: &str| {
        browser
            .get_rows()
            .iter()
            .position(|item| item.name == name && !item.hash.is_empty())
            .expect(name)
    };
    let stock_id = |name: &str| {
        browser
            .get_rows()
            .row_data(stock_index(name))
            .expect(name)
            .hash
            .to_string()
    };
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
    assert!(
        crate::control::widgets::find(&app, "develop.switch.film").is_err(),
        "Film has no switch before a stock is picked"
    );
    click_widget(&mut ui, "develop.section.film");
    click_widget(
        &mut ui,
        &format!("develop.film.row.{}", stock_index("Fujifilm Provia 100F")),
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
    assert!(!widget_checked(&ui, "develop.switch.film"));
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

fn film_previews_in_the_main_view(starter: &Path) {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    use render_core::film_stage::FilmAdapter;

    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping the Film preview render");
        return;
    };
    let workspace = tempfile::tempdir().expect("Film previews workspace");
    let root = workspace.path();
    let zip = root.join("starter-1.0.0.zip");
    std::fs::copy(starter, &zip).expect("copy starter pack");
    let catalog = root.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    ui.resize(1100, 1000);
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

    run("develop.panel.move", json!({"section": "film", "to": 0}));
    run(
        "develop.section",
        json!({"section": "film", "expanded": true}),
    );
    // The headless renderer cannot draw a GPU frame, so nothing below
    // draws the window once the photo is open.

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
            ui.wait(10);
            slint::platform::update_timers_and_animations();
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    pump(&mut ui, "the photo to open", &|ui| {
        ui.editor.develop.render_report().opened && ui.app.get_controls_enabled()
    });
    let app = ui.app.clone_strong();
    let films = app.global::<FilmBrowserState>();
    let portra = films
        .get_rows()
        .iter()
        .position(|row| row.name == "Kodak Portra 400")
        .unwrap();
    let other = films
        .get_rows()
        .iter()
        .position(|row| row.name == "Kodak Gold 200")
        .unwrap();
    let stock_hash = |index| films.get_rows().row_data(index).unwrap().hash.to_string();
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
    run("develop.film.stock", json!({"sha256": stock_hash(portra)}));
    run(
        "develop.film.set",
        json!({"exposure_ev": 1.0, "grain_amount": 0.0}),
    );
    let (committed_frame, _) = shown_frame(&ui, true);
    let saved = committed(&ui);
    let saved_steps = steps(&ui);
    let saved_render = rendering(&ui);
    let point = |id: &str| {
        crate::control::widgets::find(&app, id)
            .expect(id)
            .point(0.5, 0.5)
    };
    let hover = |id| {
        ui.dispatch(WindowEvent::PointerMoved {
            position: point(id),
        });
        // Let the property change start the timer before advancing the clock.
        slint::platform::update_timers_and_animations();
        ui.wait(500);
        slint::platform::update_timers_and_animations();
        // The preview started in that pass matches after its own delay.
        ui.wait(500);
        slint::platform::update_timers_and_animations();
    };
    let other_row = format!("develop.film.row.{other}");
    hover(&other_row);
    let hovered_render = rendering(&ui).expect("hover shows film");
    let hovered = ui
        .editor
        .edits
        .borrow()
        .document()
        .live()
        .adjustments
        .film
        .clone()
        .expect("hovered film recipe");
    assert_eq!(hovered.stock.sha256, stock_hash(other));
    assert_eq!(hovered.exposure_ev, 1.0);
    assert_ne!(shown_frame(&ui, true).0, committed_frame);
    assert_eq!(steps(&ui), saved_steps);
    hover("develop.viewport");
    assert_eq!(rendering(&ui), saved_render);
    assert_eq!(committed(&ui), saved);
    assert_eq!(steps(&ui), saved_steps);

    let filter = point("develop.film.filter");
    ui.click(filter.x, filter.y);
    for _ in 0..=other {
        ui.press_key(Key::DownArrow);
    }
    // The row is matched once it has stayed highlighted for a moment.
    slint::platform::update_timers_and_animations();
    ui.wait(500);
    slint::platform::update_timers_and_animations();
    assert_eq!(rendering(&ui), Some(hovered_render));
    ui.press_key(Key::Escape);
    assert_eq!(rendering(&ui), saved_render);
    assert_eq!(steps(&ui), saved_steps);
    ui.click(filter.x, filter.y);
    for _ in 0..=other {
        ui.press_key(Key::DownArrow);
    }
    ui.press_key(Key::Return);
    assert_eq!(committed(&ui).adjustments.film.as_ref(), Some(&hovered));
    assert_eq!(steps(&ui), saved_steps + 1);

    let (frame, quality) = shown_frame(&ui, true);
    assert_eq!(quality, develop_pyramid::Quality::Settled, "settled before");
    let (settings, steps_before, look) = (committed(&ui), steps(&ui), rendering(&ui));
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

    film_exposure_matches_the_photo(&mut ui, &pump);

    develop_settings::film::install_stage(None);
    viewport_renderer::film::install_film_renderer(None);
    ui.editor.develop.shutdown();
}

/// Choosing a stock or turning Film on matches the Film exposure to the
/// photo (the GFX 50R day shot: a slide scan with the view gain needs
/// about one and a half stops), as
/// part of the same step; other Film edits keep the exposure they hold.
/// Pumps the harness until a condition holds.
type Pump<'a> = &'a dyn Fn(&mut Harness, &str, &dyn Fn(&Harness) -> bool);

fn film_exposure_matches_the_photo(ui: &mut Harness, pump: Pump<'_>) {
    require_raw_fixtures!(["fujifilm-gfx-50r-iso100-compressed.raf"]);
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf");
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    pump(ui, "the GFX photo to open", &|ui| {
        ui.editor.develop.render_report().opened
            && ui.app.get_controls_enabled()
            && ui.editor.develop.mosaic().is_some()
    });
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params).expect(id);
    let film = || {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .film
            .clone()
    };
    let steps = || ui.editor.edits.borrow().document().history().len();
    // The match first; the meter (the default) is checked below.
    run("develop.film.exposure", json!({"choice": "match"}));
    assert_eq!(ui.app.global::<FilmBrowserState>().get_exposure(), "match");
    let provia = ui
        .app
        .global::<FilmBrowserState>()
        .get_rows()
        .iter()
        .find(|row| row.name == "Fujifilm Provia 100F" && !row.hash.is_empty())
        .expect("Provia")
        .hash
        .to_string();
    let before = (film(), steps());
    run("develop.film.stock", json!({"sha256": provia}));
    let look = film().expect("a film look");
    assert!(look.paper.is_none(), "Provia is scanned");
    assert!(
        (0.9..2.0).contains(&look.exposure_ev),
        "the matched camera exposure: {}",
        look.exposure_ev
    );
    assert_eq!(steps(), before.1 + 1, "one step with the stock");
    assert_eq!(
        ui.editor.edits.borrow().undo_label(),
        Some("Choose film stock")
    );
    run("edit.undo", json!({}));
    assert_eq!(film(), before.0, "one undo takes back stock and exposure");
    run("edit.redo", json!({}));
    assert_eq!(film(), Some(look.clone()));

    // A value the user sets stays through other Film edits.
    run("develop.film.set", json!({"exposure_ev": 0.5}));
    let table = look.table.sha256.clone();
    run("develop.film.table", json!({"sha256": table}));
    assert_eq!(film().unwrap().exposure_ev, 0.5);
    // Turning Film off and on again matches again.
    run("develop.film.enable", json!({"enabled": false}));
    assert_eq!(film().unwrap().exposure_ev, 0.5);
    let steps_before = steps();
    run("develop.film.enable", json!({"enabled": true}));
    let on = film().unwrap();
    assert_eq!(on.exposure_ev, look.exposure_ev);
    assert_eq!(steps(), steps_before + 1);

    // A new slide look is brightened as a scanner does. Without it, the
    // match needs more camera exposure for the same brightness.
    assert!(on.slide_view_gain, "a new slide look has the view gain");
    assert!(ui.app.global::<FilmState>().get_scans_slide());
    assert!(ui.app.global::<FilmState>().get_slide_view_gain());
    run("develop.film.set", json!({"slide_view_gain": false}));
    let plain = film().unwrap();
    assert!(!plain.slide_view_gain);
    assert!(!ui.app.global::<FilmState>().get_slide_view_gain());
    assert!(
        plain.exposure_ev > on.exposure_ev + 0.2,
        "without the gain the match exposes more: {} against {}",
        plain.exposure_ev,
        on.exposure_ev
    );
    run("edit.undo", json!({}));
    assert_eq!(film(), Some(on.clone()), "one undo puts the gain back");

    // A new slide look develops with grey-referenced couplers. Turning them
    // off, as in a look saved before they existed, is one step.
    assert!(
        on.grey_referenced_couplers,
        "a new slide look is grey-referenced"
    );
    run(
        "develop.film.set",
        json!({"grey_referenced_couplers": false}),
    );
    assert!(!film().unwrap().grey_referenced_couplers);
    assert_eq!(ui.editor.edits.borrow().undo_label(), Some("Adjust Film"));
    run("edit.undo", json!({}));
    assert_eq!(
        film(),
        Some(on.clone()),
        "one undo puts the grey reference back"
    );

    let live = || {
        ui.editor
            .edits
            .borrow()
            .document()
            .live()
            .adjustments
            .film
            .clone()
    };
    let state = ui.app.global::<FilmBrowserState>();
    let filter = crate::control::widgets::find(&ui.app, "develop.film.filter")
        .expect("film filter")
        .point(0.5, 0.5);
    ui.click(filter.x, filter.y);
    state.invoke_filter_edited("".into());
    let rows = state.get_rows().row_count();
    assert!(rows > 5, "a list to move through: {rows} rows");

    // Previews of films not yet matched on this photo. No print has been
    // matched here, so the first print keeps the picture until its match;
    // the next one shows at once at that print's EV, then its own match.
    let hash = |index: usize| {
        state
            .get_rows()
            .row_data(index)
            .expect("row")
            .hash
            .to_string()
    };
    let prints: Vec<i32> = state
        .get_rows()
        .iter()
        .enumerate()
        .filter(|(index, row)| !row.hash.is_empty() && row.note != "Scanned" && *index + 1 < rows)
        .map(|(index, _)| index as i32)
        .collect();
    assert!(prints.len() >= 3, "{prints:?}");
    let settle = || {
        ui.wait(500);
        slint::platform::update_timers_and_animations();
    };
    let matches = film::match_count();
    state.invoke_hovered(prints[0]);
    assert_eq!(live(), Some(on.clone()), "the first print waits");
    settle();
    let print = live().expect("the print matched");
    assert_eq!(print.stock.sha256, hash(prints[0] as usize));
    assert!(print.paper.is_some());
    assert_eq!(film::match_count(), matches + 1);
    state.invoke_hovered(prints[1]);
    let estimate = live().expect("a print estimate");
    assert_eq!(estimate.stock.sha256, hash(prints[1] as usize));
    assert_eq!(estimate.print_exposure_ev, print.print_exposure_ev);
    settle();
    let next = live().expect("matched");
    assert_eq!(next.stock.sha256, hash(prints[1] as usize));
    assert_eq!(film::match_count(), matches + 2);
    eprintln!(
        "print estimate {} EV, then matched {} EV",
        estimate.print_exposure_ev, next.print_exposure_ev
    );
    let last_print = next.print_exposure_ev;
    // An undo before the match is due: no preview lands, nothing matches.
    state.invoke_left();
    run("develop.film.set", json!({"grain_amount": 10.0}));
    let grained = film();
    state.invoke_hovered(prints[2]);
    assert_eq!(
        live().map(|look| look.print_exposure_ev),
        Some(last_print),
        "the estimate shows"
    );
    run("edit.undo", json!({}));
    assert_eq!(film(), Some(on.clone()));
    settle();
    assert_eq!(film::match_count(), matches + 2, "no match after the undo");
    assert_eq!(live(), Some(on.clone()), "no preview after the undo");
    run("edit.redo", json!({}));
    assert_eq!(film(), grained);
    run("edit.undo", json!({}));
    let steps_before = steps();

    // Holding an arrow key down the list previews each row as it passes
    // and matches only the row it stops on.
    // Up and down the list, ending on its last row, as a held key repeats.
    let sweeps = 100usize.div_ceil(2 * rows) * 2 + 1;
    let matches = film::match_count();
    let started = Instant::now();
    for sweep in 0..sweeps {
        let key = if sweep % 2 == 0 {
            Key::DownArrow
        } else {
            Key::UpArrow
        };
        for _ in 0..rows {
            ui.press_key(key);
            slint::platform::update_timers_and_animations();
        }
    }
    let held = started.elapsed();
    assert_eq!(state.get_highlighted() as usize, rows - 1);
    assert_eq!(
        film::match_count(),
        matches,
        "no match while the key is held"
    );
    let last = state
        .get_rows()
        .row_data(state.get_highlighted() as usize)
        .expect("a highlighted row");
    // A film not yet matched on the photo shows at once at the exposure
    // last matched there for its route: the last row is a print.
    let shown = live().expect("the estimate");
    assert_eq!(shown.stock.sha256, last.hash.as_str());
    assert!(shown.paper.is_some(), "{shown:?}");
    assert_eq!(
        shown.print_exposure_ev, last_print,
        "at the last print's EV"
    );
    ui.wait(500);
    slint::platform::update_timers_and_animations();
    assert_eq!(film::match_count(), matches + 1, "the last row is matched");
    let settled = live().expect("previewing");
    assert_eq!(settled.stock.sha256, last.hash.as_str());
    assert_eq!(steps(), steps_before, "previews record nothing");
    eprintln!(
        "{} presses over {rows} rows in {held:?}; matched {} EV, print {} EV",
        sweeps * rows,
        settled.exposure_ev,
        settled.print_exposure_ev
    );
    // Choosing it reuses that match, and so does previewing it again.
    ui.press_key(Key::Return);
    assert_eq!(film(), Some(settled.clone()));
    assert_eq!(
        film::match_count(),
        matches + 1,
        "the choice reuses the match"
    );
    run("edit.undo", json!({}));
    assert_eq!(film(), Some(on.clone()));
    ui.click(filter.x, filter.y);
    for _ in 0..rows {
        ui.press_key(Key::DownArrow);
    }
    assert_eq!(
        live(),
        Some(settled.clone()),
        "a film tried before shows at once"
    );
    assert_eq!(film::match_count(), matches + 1);
    ui.press_key(Key::Escape);
    assert_eq!(film(), Some(on.clone()));

    // With "Leave exposure alone" in Settings, choosing a film or turning
    // Film on keeps the exposure, and previews show at once.
    run("develop.film.exposure", json!({"choice": "off"}));
    assert_eq!(state.get_exposure(), "off");
    let ektar = state
        .get_rows()
        .iter()
        .find(|row| row.name == "Kodak Ektar 100" && !row.hash.is_empty())
        .expect("Ektar")
        .hash
        .to_string();
    let matches = film::match_count();
    run("develop.film.stock", json!({"sha256": ektar}));
    let kept = film().expect("Ektar");
    assert_eq!(
        (kept.exposure_ev, kept.print_exposure_ev),
        (on.exposure_ev, on.print_exposure_ev)
    );
    run("develop.film.enable", json!({"enabled": false}));
    run("develop.film.enable", json!({"enabled": true}));
    assert_eq!(film().unwrap().print_exposure_ev, on.print_exposure_ev);
    ui.click(filter.x, filter.y);
    ui.press_key(Key::DownArrow);
    ui.press_key(Key::DownArrow);
    assert!(live().is_some_and(|look| look.exposure_ev == on.exposure_ev));
    ui.press_key(Key::Escape);
    assert_eq!(film::match_count(), matches, "nothing matched");

    // The meter places a slide darker than the match, as a light meter at
    // the film's speed would. It reads the film's input, so the scanner's
    // view gain does not move it.
    run("develop.film.exposure", json!({"choice": "meter"}));
    assert_eq!(state.get_exposure(), "meter");
    run("develop.film.stock", json!({"sha256": provia}));
    let metered = film().expect("Provia");
    assert!(
        metered.exposure_ev < on.exposure_ev - 0.3,
        "metered {} against matched {}",
        metered.exposure_ev,
        on.exposure_ev
    );
    run("develop.film.set", json!({"slide_view_gain": false}));
    assert_eq!(film().unwrap().exposure_ev, metered.exposure_ev);
    run("edit.undo", json!({}));

    // A photo with nothing to match (crushed to black): the exposure
    // stays as the user has it, also after the user changes it and the
    // film is chosen again or Film is turned off and on.
    run(
        "develop.set",
        json!({"light.exposure": -5.0, "light.blacks": -100.0}),
    );
    let portra = state
        .get_rows()
        .iter()
        .find(|row| row.name == "Kodak Portra 400" && !row.hash.is_empty())
        .expect("Portra")
        .hash
        .to_string();
    let matches = film::match_count();
    let carried = film().expect("a look").print_exposure_ev;
    run("develop.film.stock", json!({"sha256": portra}));
    assert_eq!(film::match_count(), matches + 1, "measured");
    assert_eq!(film().unwrap().print_exposure_ev, carried, "kept");
    run("develop.film.set", json!({"print_exposure_ev": 0.4}));
    run("develop.film.enable", json!({"enabled": false}));
    run("develop.film.enable", json!({"enabled": true}));
    assert_eq!(film().unwrap().print_exposure_ev, 0.4, "after off and on");
    run("develop.film.stock", json!({"sha256": ektar}));
    assert_eq!(film().unwrap().print_exposure_ev, 0.4, "another film");
    run("develop.film.stock", json!({"sha256": portra}));
    assert_eq!(film().unwrap().print_exposure_ev, 0.4, "picked again");
    assert_eq!(film::match_count(), matches + 2, "only Ektar is measured");
}
