//! G and E still go to the Library and the Loupe after using Develop's
//! controls (#500), while the controls keep the keys they use: the arrows
//! nudge a slider that has the focus, and a text field takes letters.

use super::*;
use serde_json::json;

/// The three fixtures in a Library, the first open in Develop.
fn develop_from_library(name: &str) -> (PathBuf, Harness, Rc<RefCell<LibraryController>>) {
    let (workspace, mut ui, library) = library_of_three(name);
    ui.key('d');
    in_develop(&mut ui);
    (workspace, ui, library)
}

/// The three fixtures in the Library's grid.
fn library_of_three(name: &str) -> (PathBuf, Harness, Rc<RefCell<LibraryController>>) {
    crate::assert_test_mode();
    let workspace = std::env::temp_dir().join(format!("desktop-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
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
    library
        .borrow_mut()
        .open_folder(&three_fixtures())
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    (workspace, ui, library)
}

/// Back in Develop: never rendered on a GPU, so nothing opens; enable the
/// controls.
fn in_develop(ui: &mut Harness) {
    assert_eq!(layout::View::of(&ui.app), layout::View::Develop);
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.render();
}

/// G goes to the Library and E to the Loupe, each straight from where
/// `using` left the keyboard focus; D comes back to Develop.
fn assert_shortcuts(ui: &mut Harness, mut using: impl FnMut(&mut Harness), after: &str) {
    for (key, view) in [('g', layout::View::Library), ('e', layout::View::Loupe)] {
        using(ui);
        ui.render();
        ui.key(key);
        ui.render();
        assert_eq!(
            layout::View::of(&ui.app),
            view,
            "{} after {after}",
            key.to_ascii_uppercase()
        );
        ui.key('d');
        in_develop(ui);
    }
}

fn press_widget(ui: &mut Harness, id: &str) {
    let at = crate::control::widgets::find(&ui.app, id)
        .expect(id)
        .point(0.5, 0.5);
    ui.click(at.x, at.y);
    ui.render();
}

#[test]
fn shortcuts_work_after_using_develop_controls() {
    require_raw_fixtures!(@three);
    let (workspace, mut ui, library) = develop_from_library("shortcut-focus");
    let commands = Rc::clone(&ui.editor.commands);
    const SLIDER: &str = "slider.light.exposure";

    assert_shortcuts(
        &mut ui,
        |ui| {
            let before = ui.live_exposure();
            scroll_panel_to(ui, SLIDER);
            drag_widget(ui, SLIDER, (40.0, 0.0), |_| {});
            assert_ne!(ui.live_exposure(), before, "the drag moved Exposure");
        },
        "dragging Exposure",
    );

    // The arrows nudge the slider that has the focus, again and again, and
    // G still works after them.
    assert_shortcuts(
        &mut ui,
        |ui| {
            scroll_panel_to(ui, SLIDER);
            press_widget(ui, SLIDER);
            for nudge in 1..=2 {
                let before = ui.exposure();
                ui.press_key(Key::LeftArrow);
                ui.render();
                assert!(ui.exposure() < before, "nudge {nudge}: {before}");
            }
        },
        "nudging Exposure with the arrows",
    );

    // A section heading, shut and opened again.
    assert_shortcuts(
        &mut ui,
        |ui| {
            scroll_panel_to(ui, "develop.section.light");
            press_widget(ui, "develop.section.light");
            press_widget(ui, "develop.section.light");
        },
        "a section heading",
    );

    // A menu, a choice picked with the pointer.
    assert_shortcuts(
        &mut ui,
        |ui| {
            const MENU: &str = "develop.white_balance.mode";
            scroll_panel_to(ui, MENU);
            press_widget(ui, MENU);
            press_widget(ui, &format!("{MENU}.0"));
        },
        "the White Balance menu",
    );

    // The panel hidden while its slider has the focus: the keys come back
    // to Develop.
    assert_shortcuts(
        &mut ui,
        |ui| {
            if !ui.app.global::<LayoutState>().get_side_panel() {
                commands
                    .execute("view.side_panel", &json!({}))
                    .expect("show");
            }
            scroll_panel_to(ui, SLIDER);
            press_widget(ui, SLIDER);
            commands
                .execute("view.side_panel", &json!({}))
                .expect("hide");
            ui.render();
            assert!(!ui.app.global::<LayoutState>().get_side_panel());
        },
        "hiding the panel",
    );
    commands
        .execute("view.side_panel", &json!({}))
        .expect("show");
    ui.render();

    // A text field takes letters: in the Library, G and E go into the
    // keyword field instead of changing the view.
    ui.key('g');
    ui.render();
    ui.shortcut(&[Key::Control], 'k');
    ui.render();
    const FIELD: &str = "keyword.add.field";
    crate::control::widgets::find(&ui.app, FIELD).expect("the keyword field");
    type_text(&ui, "ge");
    ui.render();
    assert_eq!(layout::View::of(&ui.app), layout::View::Library);
    assert_eq!(
        crate::control::widgets::find(&ui.app, FIELD)
            .expect("the keyword field")
            .to_json()["value"],
        "ge"
    );

    drop(ui);
    drop(library);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Film panel's sliders (#500): every edit used to rebuild their rows,
/// so the slider just used, which has the keyboard focus, went away and
/// took the keys with it.
#[test]
fn shortcuts_work_after_film_sliders() {
    require_raw_fixtures!(@three);
    let Some(starter) = std::env::var_os("LYSARKIV_FILM_PACK")
        .or_else(|| std::env::var_os("PHOTO_WORKFLOW_FILM_PACK"))
    else {
        eprintln!("Skipping Film shortcut check: set LYSARKIV_FILM_PACK to the starter pack ZIP.");
        return;
    };
    let (workspace, mut ui, library) = develop_from_library("shortcut-focus-film");
    let zip = workspace.join("starter-1.0.0.zip");
    std::fs::copy(&starter, &zip).expect("copy starter pack");
    ui.editor.set_data_root(Some(&workspace));
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params| commands.execute(id, &params).expect(id);
    run("film.pack.install", json!({"path": zip}));
    let app = ui.app.clone_strong();
    let film = app.global::<FilmBrowserState>();
    let portra = film
        .get_rows()
        .iter()
        .find(|row| row.name == "Kodak Portra 400")
        .expect("Portra")
        .hash;
    run("develop.film.stock", json!({"sha256": portra.as_str()}));
    run(
        "develop.panel.show",
        json!({"section": "film", "shown": true}),
    );
    run("develop.panel.move", json!({"section": "film", "to": 0}));
    ui.render();
    if !widget_expanded(&ui, "develop.section.film") {
        scroll_panel_to(&mut ui, "develop.section.film");
        press_widget(&mut ui, "develop.section.film");
    }
    let editor = Rc::clone(&ui.editor);
    let camera_exposure = || {
        editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .film
            .as_ref()
            .expect("Film recipe")
            .exposure_ev
    };
    const SLIDER: &str = "develop.film.exposure_ev";

    assert_shortcuts(
        &mut ui,
        |ui| {
            let before = camera_exposure();
            scroll_panel_to(ui, SLIDER);
            drag_widget(ui, SLIDER, (30.0, 0.0), |_| {});
            ui.render();
            assert_ne!(camera_exposure(), before, "the drag moved Camera exposure");
        },
        "dragging Camera exposure",
    );

    assert_shortcuts(
        &mut ui,
        |ui| {
            scroll_panel_to(ui, SLIDER);
            press_widget(ui, SLIDER);
            for nudge in 1..=2 {
                let before = camera_exposure();
                ui.press_key(Key::RightArrow);
                ui.render();
                assert!(camera_exposure() > before, "nudge {nudge}: {before}");
            }
        },
        "nudging Camera exposure with the arrows",
    );

    drop(film);
    drop(app);
    drop(ui);
    drop(library);
    let _ = std::fs::remove_dir_all(&workspace);
}

fn widget_expanded(ui: &Harness, id: &str) -> bool {
    crate::control::widgets::find(&ui.app, id)
        .expect(id)
        .to_json()["expanded"]
        == true
}

/// A dialog keeps its keys when the field that had them goes: naming an
/// Export profile ends with the field gone, and the next keys still reach
/// the dialog, not the grid under it.
#[test]
fn export_dialog_keeps_its_keys_after_naming_a_profile() {
    require_raw_fixtures!(@three);
    let (workspace, mut ui, library) = library_of_three("shortcut-focus-dialog");
    ui.editor
        .presets
        .borrow_mut()
        .set_root(Some(&workspace.join("data")));
    let _export = export::install(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let state = app.global::<ExportState>();
    ui.press_key(Key::Home);
    ui.render();
    let current = selected_tile(&ui.app);
    assert!(current.is_some());

    let name_a_profile = |ui: &mut Harness, name: &str, end: Key| {
        ui.shortcut(&[Key::Control, Key::Shift], 'E');
        ui.render();
        assert!(state.get_dialog_open());
        press_widget(ui, "export.profile.save");
        assert_eq!(state.get_naming_profile(), 1);
        type_text(ui, name);
        ui.press_key(end);
        ui.render();
        assert_eq!(state.get_naming_profile(), 0, "{name}");
        assert!(state.get_dialog_open(), "{name}");
        // Neither the view's shortcuts nor the grid's arrows act under
        // the dialog.
        ui.key('e');
        ui.press_key(Key::RightArrow);
        ui.render();
        assert_eq!(layout::View::of(&ui.app), layout::View::Library, "{name}");
        assert_eq!(selected_tile(&ui.app), current, "{name}");
        assert!(state.get_dialog_open(), "{name}");
    };

    // Return saves the profile; Escape then closes the dialog.
    name_a_profile(&mut ui, "Web", Key::Return);
    assert_eq!(state.get_profile_index(), 1);
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!state.get_dialog_open(), "Escape after Return");

    // Escape leaves the name; Escape again closes the dialog.
    name_a_profile(&mut ui, "Print", Key::Escape);
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!state.get_dialog_open(), "Escape after Escape");

    // With the dialog gone, the keys reach the view again.
    ui.key('e');
    ui.render();
    assert_eq!(layout::View::of(&ui.app), layout::View::Loupe);

    drop(ui);
    drop(library);
    let _ = std::fs::remove_dir_all(&workspace);
}
