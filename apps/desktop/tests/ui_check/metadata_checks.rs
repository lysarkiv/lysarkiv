use super::*;

/// #191: the grid's Info panel (View ▸ Show Info Panel, I) starts hidden, shows
/// the current photo's metadata in sections (the Fujifilm recipe only for
/// Fujifilm files), takes its width from the grid and fits a 13" screen;
/// `ui.inspect`'s `info` reports what it shows, also while hidden.
pub(super) fn info_panel_shows_the_current_photos_metadata_and_fits_a_13_inch_screen() {
    use crate::control::widgets;

    let fixtures = three_fixtures();
    let workspace = std::env::temp_dir().join(format!("desktop-info-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let commands = Rc::clone(&ui.editor.commands);
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let report = |library: &RefCell<LibraryController>| {
        library.borrow().info_report().expect("a current photo")
    };
    let value = |report: &serde_json::Value, title: &str, label: &str| -> Option<String> {
        report["sections"]
            .as_array()?
            .iter()
            .find(|section| section["title"] == title)?["rows"]
            .as_array()?
            .iter()
            .find(|row| row["label"] == label)
            .and_then(|row| row["value"].as_str().map(str::to_owned))
    };

    assert!(commands.is_enabled("view.info"));
    assert!(!ui.app.global::<LayoutState>().get_info(), "starts hidden");
    assert!(!shown(&ui, "info"));
    let grid_width = |ui: &Harness| widgets::find(&ui.app, "grid").expect("grid").rect().2;
    let full = grid_width(&ui);

    // The first photo (the GFX 50R) is current; its report is there while
    // the panel is hidden.
    ui.press_key(Key::Home);
    let gfx = report(&library);
    assert_eq!(gfx["shown"], false);
    assert_eq!(gfx["photo"], "fujifilm-gfx-50r-iso100-compressed.raf");
    let titles: Vec<&str> = gfx["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|section| section["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Camera & Lens",
            "Exposure",
            "Capture",
            "Fujifilm recipe",
            "IPTC",
            "File"
        ]
    );
    assert_eq!(
        value(&gfx, "Camera & Lens", "Serial").as_deref(),
        Some("84055959")
    );
    assert_eq!(
        value(&gfx, "Camera & Lens", "Lens").as_deref(),
        Some("GF45mmF2.8 R WR")
    );
    assert_eq!(
        value(&gfx, "Fujifilm recipe", "White balance").as_deref(),
        Some("Daylight")
    );
    assert_eq!(
        value(&gfx, "IPTC", "Creator").as_deref(),
        Some("DANIEL LAWRENCE LU")
    );
    assert_eq!(value(&gfx, "File", "Sidecar").as_deref(), Some("None"));
    assert_eq!(
        value(&gfx, "File", "Sidecar state").as_deref(),
        Some("Absent")
    );
    assert_eq!(gfx["details"]["camera"]["serial_number"], "84055959");

    // I shows it beside the grid, which gives up the panel's width.
    ui.key('i');
    ui.render();
    assert!(ui.app.global::<LayoutState>().get_info());
    assert!(shown(&ui, "info") && shown(&ui, "info.rows"));
    assert_eq!(report(&library)["shown"], true);
    assert_eq!(layout::inspect(&ui.app)["info"], true);
    let panel = ui.app.global::<Metrics>().get_panel_width();
    let (x, _, width, _) = widgets::find(&ui.app, "info").expect("info").rect();
    assert!((width - panel).abs() < 1.0, "{width}");
    assert!(
        (x + width - WIDTH as f32).abs() < 1.0,
        "at the right edge: {x}"
    );
    assert!(
        (full - grid_width(&ui) - panel).abs() < 1.5,
        "the grid reflowed"
    );
    // On a 13" MacBook (1440x900 less the title bar) it spans the grid's
    // height inside the window, its rows scrolling. (The software
    // renderer's buffer stays the harness's size, so this reads the layout
    // without drawing it.)
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    let (x, y, width, height) = widgets::find(&ui.app, "info").expect("info").rect();
    assert!(
        (x + width - 1440.0).abs() < 1.0 && (y + height - 891.0).abs() < 1.0,
        "{x} {y} {width} {height}"
    );
    let (_, rows_top, _, rows_height) = widgets::find(&ui.app, "info.rows").expect("rows").rect();
    assert!(rows_top >= y && rows_top + rows_height <= 891.5);
    // Beside the Library sidebar (#228).
    assert!(grid_width(&ui) >= 1440.0 - 2.0 * panel - 1.5);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();
    let rows = ui.app.global::<InfoState>().get_rows();
    assert_eq!(
        rows.iter().filter(|row| row.heading).count(),
        titles.len(),
        "one heading per section"
    );
    assert_eq!(
        ui.app.global::<InfoState>().get_photo(),
        "fujifilm-gfx-50r-iso100-compressed.raf"
    );
    ui.snapshot("info-1-gfx");

    // It follows the current photo: the K10D has no Fujifilm recipe.
    ui.press_key(Key::End);
    ui.render();
    let k10d = report(&library);
    assert_eq!(k10d["photo"], "pentax-k10d-iso100.pef");
    assert_eq!(value(&k10d, "Fujifilm recipe", "Film simulation"), None);
    assert_eq!(
        value(&k10d, "Camera & Lens", "Firmware").as_deref(),
        Some("K10D Ver 1.31")
    );
    assert_eq!(
        ui.app.global::<InfoState>().get_photo(),
        "pentax-k10d-iso100.pef"
    );
    ui.snapshot("info-2-k10d");

    // The View menu's command hides it again, and the grid takes the width
    // back.
    commands
        .execute("view.info", &serde_json::json!({ "shown": false }))
        .expect("hide");
    ui.render();
    assert!(!shown(&ui, "info"));
    assert!((grid_width(&ui) - full).abs() < 1.0);

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// #191 phase 2: the Info panel's Edit Metadata fields edit the catalog
/// (never the originals) for the selected photo, or every selected photo
/// with mixed values shown as such; typing never culls, and Cmd+Z while
/// typing undoes the text, not the Library; Return commits one undo step
/// and gives the keys back to the grid; keywords complete from the
/// catalog; the filter bar searches the file name, title, caption and
/// keywords and filters on keywords; the Loupe edits its own photo; and it
/// all fits a 13" screen.
pub(super) fn info_panel_edits_metadata_in_the_catalog_and_the_filter_bar_searches_it() {
    use crate::control::widgets;

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-describe-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let originals = |_: ()| -> Vec<(PathBuf, u64, std::time::SystemTime)> {
        let mut files: Vec<_> = std::fs::read_dir(&fixtures)
            .expect("fixtures")
            .filter_map(Result::ok)
            .map(|entry| {
                let meta = entry.metadata().expect("metadata");
                (entry.path(), meta.len(), meta.modified().expect("mtime"))
            })
            .collect();
        files.sort();
        files
    };
    let before_files = originals(());
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let commands = Rc::clone(&ui.editor.commands);
    let app = ui.app.clone_strong();
    let info = app.global::<InfoState>();
    let field = |id: &str| -> InfoField {
        info.get_fields()
            .iter()
            .find(|field| field.id == id)
            .unwrap_or_else(|| panic!("no field {id}"))
    };
    let photo = |library: &RefCell<LibraryController>, name: &str| {
        library
            .borrow()
            .photos()
            .into_iter()
            .find(|photo| photo.file_name.contains(name))
            .cloned()
            .expect("photo")
    };
    let title_of = |library: &RefCell<LibraryController>, name: &str| {
        photo(library, name)
            .effective_descriptive()
            .and_then(|descriptive| descriptive.title.clone())
            .unwrap_or_default()
    };
    let keywords_of = |library: &RefCell<LibraryController>, name: &str| {
        photo(library, name)
            .effective_descriptive()
            .map(|descriptive| descriptive.keywords.clone())
            .unwrap_or_default()
    };
    let steps = |ui: &Harness| ui.app.global::<CullState>().get_undo_label().to_string();

    // Edit Metadata (Photo menu) opens the fields under the Info panel,
    // showing the panel; the GFX's own creator is there to edit.
    ui.press_key(Key::Home);
    assert!(commands.is_enabled("info.edit"));
    assert!(!info.get_editing());
    commands
        .execute("info.edit", &serde_json::json!({ "on": true }))
        .expect("edit");
    ui.render();
    assert!(info.get_editing() && info.get_editable());
    assert!(ui.app.global::<LayoutState>().get_info());
    assert!(widgets::find(&ui.app, "info.fields").is_ok());
    assert_eq!(field("creator").value, "DANIEL LAWRENCE LU");
    assert_eq!(field("title").value, "");
    assert_eq!(info.get_edit_note(), "");
    let report = library.borrow().info_report().expect("report");
    assert_eq!(report["edit"]["open"], true);
    assert_eq!(report["edit"]["photos"], 1);

    // Typing letters that are culling keys types them; nothing is culled.
    let culled = photo(&library, "gfx").culling;
    click_widget(&mut ui, "info.field.title");
    type_text(&ui, "Pux 15 harbour");
    ui.render();
    assert_eq!(photo(&library, "gfx").culling, culled, "typing never culls");
    assert_eq!(title_of(&library, "gfx"), "", "not stored before Return");
    // Cmd+Z while typing is the field's own undo, not the Library's.
    let undo_before = steps(&ui);
    ui.shortcut(&[Key::Control], 'z');
    ui.render();
    assert_eq!(steps(&ui), undo_before);
    assert_eq!(photo(&library, "gfx").culling, culled);
    // Select the field's text and type over it, then Return commits it as
    // one undo step and gives the keys back to the grid.
    ui.shortcut(&[Key::Control], 'a');
    type_text(&ui, "Harbour at dusk");
    ui.press_key(Key::Return);
    ui.render();
    assert_eq!(title_of(&library, "gfx"), "Harbour at dusk");
    assert_eq!(field("title").value, "Harbour at dusk");
    assert_eq!(steps(&ui), "Undo Edit Title");
    ui.key('3');
    ui.render();
    assert_eq!(
        photo(&library, "gfx").culling.rating,
        3,
        "the grid has the keys"
    );
    ui.snapshot("describe-1-title");

    // Esc drops what was typed.
    click_widget(&mut ui, "info.field.caption");
    type_text(&ui, "never stored");
    ui.press_key(Key::Escape);
    ui.render();
    let caption = photo(&library, "gfx")
        .effective_descriptive()
        .and_then(|descriptive| descriptive.caption.clone())
        .unwrap_or_default();
    assert_eq!(caption, "");

    // Keywords from the control channel, then the K10D's from the field,
    // completing one from the catalog with Tab.
    commands
        .execute(
            "info.set",
            &serde_json::json!({ "field": "keywords", "value": "harbour, night" }),
        )
        .expect("keywords");
    assert_eq!(keywords_of(&library, "gfx"), ["harbour", "night"]);
    ui.press_key(Key::End);
    ui.render();
    click_widget(&mut ui, "info.field.keywords");
    type_text(&ui, "ha");
    ui.render();
    assert_eq!(
        info.get_suggestions().iter().collect::<Vec<_>>(),
        ["harbour"]
    );
    assert!(widgets::find(&ui.app, "info.suggestions").is_ok());
    ui.press_key(Key::Tab);
    type_text(&ui, "boat");
    ui.snapshot("describe-2-keywords");
    ui.press_key(Key::Return);
    ui.render();
    // Keywords are kept in name order (#228 step 2).
    assert_eq!(keywords_of(&library, "k10d"), ["boat", "harbour"]);

    // All three: the title differs (Mixed), the keywords they share
    // (none) are the value and the rest are listed; a keyword typed there
    // is added to every photo, keeping each one's own.
    commands
        .execute("library.select_all", &serde_json::Value::Null)
        .expect("select all");
    ui.render();
    assert_eq!(info.get_edit_note(), "Applies to 3 selected photos");
    let title = field("title");
    assert!(title.mixed && title.value.is_empty() && title.placeholder == "Mixed");
    let keywords = field("keywords");
    assert!(keywords.mixed && keywords.value.is_empty());
    assert_eq!(keywords.hint, "On some: boat, harbour, night");
    ui.snapshot("describe-3-mixed");
    // Committing a mixed field empty changes nothing.
    click_widget(&mut ui, "info.field.title");
    ui.press_key(Key::Return);
    assert_eq!(title_of(&library, "gfx"), "Harbour at dusk");
    click_widget(&mut ui, "info.field.keywords");
    type_text(&ui, "Denmark");
    ui.press_key(Key::Return);
    ui.render();
    assert_eq!(
        keywords_of(&library, "gfx"),
        ["Denmark", "harbour", "night"]
    );
    assert_eq!(
        keywords_of(&library, "k10d"),
        ["boat", "Denmark", "harbour"]
    );
    assert_eq!(keywords_of(&library, "x-pro2"), ["Denmark"]);
    assert_eq!(steps(&ui), "Undo Edit Keywords (3 Photos)");
    assert_eq!(field("keywords").value, "Denmark");
    // A creator for all of them replaces each one's own.
    commands
        .execute(
            "info.set",
            &serde_json::json!({ "field": "creator", "value": "Thomas Kjær" }),
        )
        .expect("creator");
    assert_eq!(field("creator").value, "Thomas Kjær");
    assert!(!field("creator").mixed);

    // Undo and redo, as Edit ▸ Undo does.
    commands
        .execute("edit.undo", &serde_json::Value::Null)
        .expect("undo creator");
    assert_eq!(field("creator").value, "");
    assert!(field("creator").mixed);
    commands
        .execute("edit.undo", &serde_json::Value::Null)
        .expect("undo keywords");
    assert_eq!(keywords_of(&library, "x-pro2"), Vec::<String>::new());
    assert_eq!(keywords_of(&library, "gfx"), ["harbour", "night"]);
    commands
        .execute("edit.redo", &serde_json::Value::Null)
        .expect("redo keywords");
    assert_eq!(keywords_of(&library, "x-pro2"), ["Denmark"]);

    // The filter bar: the search field filters as you type on the title
    // (and file name, caption and keywords), suggesting keywords; Tab
    // filters on the first, and its chip stops it.
    click_widget(&mut ui, "filter.search");
    type_text(&ui, "dusk");
    ui.render();
    assert_eq!(library.borrow().filter().text, "dusk");
    assert_eq!(library.borrow().shown_count(), 1);
    assert_eq!(ui.app.global::<LibraryState>().get_filter().text, "dusk");
    ui.shortcut(&[Key::Control], 'a');
    type_text(&ui, "har");
    ui.render();
    assert_eq!(library.borrow().shown_count(), 2);
    assert!(widgets::find(&ui.app, "filter.suggestion.harbour").is_ok());
    ui.snapshot("describe-4-search");
    ui.press_key(Key::Tab);
    ui.render();
    let harbour = library.borrow().keyword_named("harbour").expect("harbour");
    assert_eq!(library.borrow().filter().keywords, [harbour]);
    assert_eq!(library.borrow().filter().text, "");
    assert_eq!(library.borrow().shown_count(), 2);
    click_widget(&mut ui, "filter.keyword.harbour");
    assert!(library.borrow().filter().keywords.is_empty());
    assert_eq!(library.borrow().shown_count(), 3);
    // With nothing typed, Esc gives the keys back to the grid.
    ui.press_key(Key::Escape);
    let undo_before = steps(&ui);
    ui.key('2');
    ui.render();
    assert_eq!(library.borrow().filter().text, "");
    assert_ne!(steps(&ui), undo_before, "2 rated in the grid");
    // The file name, from the control channel, and Esc clears the field.
    commands
        .execute("library.filter", &serde_json::json!({ "text": "K10D" }))
        .expect("search");
    ui.render();
    assert_eq!(library.borrow().shown_count(), 1);
    commands
        .execute(
            "library.filter",
            &serde_json::json!({ "text": "", "keyword": "Denmark", "on": true }),
        )
        .expect("keyword");
    assert_eq!(library.borrow().shown_count(), 3);
    commands
        .execute("library.filter", &serde_json::json!({ "clear": true }))
        .expect("clear");
    assert!(library.borrow().filter().keywords.is_empty());

    // On a 13" screen the panel, with the fields open, stays inside the
    // window, its fields starting near the top.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    let (x, y, width, height) = widgets::find(&ui.app, "info").expect("info").rect();
    assert!(
        (x + width - 1440.0).abs() < 1.0 && (y + height - 891.0).abs() < 1.0,
        "{x} {y} {width} {height}"
    );
    let (_, top, _, _) = widgets::find(&ui.app, "info.fields")
        .expect("fields")
        .rect();
    assert!(top >= y && top < y + 120.0, "{top}");
    let (search_x, _, search_width, _) = widgets::find(&ui.app, "filter.search")
        .expect("search")
        .rect();
    assert!(search_x + search_width < 1440.0 - width);
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();

    // In the Loupe the fields edit the photo it shows, not the selection.
    ui.press_key(Key::Home);
    ui.key('e');
    ui.render();
    assert!(ui.app.global::<LoupeState>().get_active());
    assert_eq!(library.borrow().edit_targets().len(), 1);
    commands
        .execute(
            "info.set",
            &serde_json::json!({ "field": "city", "value": "København" }),
        )
        .expect("city");
    assert_eq!(field("city").value, "København");
    let city = |library: &RefCell<LibraryController>, name: &str| {
        photo(library, name)
            .effective_descriptive()
            .and_then(|descriptive| descriptive.location.city.clone())
            .unwrap_or_default()
    };
    assert_eq!(city(&library, "gfx"), "København");
    assert_eq!(city(&library, "k10d"), "");
    ui.snapshot("describe-5-loupe");
    ui.press_key(Key::Escape);
    ui.render();

    // A new Library reads the edits back from the catalog.
    library.borrow_mut().shutdown();
    drop(library);
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let library = super::test_library(&ui, paths);
    library.borrow_mut().open_folder(&fixtures).expect("reopen");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !library.borrow().is_idle() || library.borrow().photos().len() < 3 {
        assert!(Instant::now() < deadline, "reopening timed out");
        library.borrow_mut().drain();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(title_of(&library, "gfx"), "Harbour at dusk");
    assert_eq!(keywords_of(&library, "x-pro2"), ["Denmark"]);
    assert_eq!(city(&library, "gfx"), "København");
    library.borrow_mut().shutdown();
    drop(library);
    drop(app);
    drop(ui);

    // The originals are untouched.
    assert_eq!(originals(()), before_files);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn sidecars_are_opt_in_and_keyword_changes_reach_other_folders() {
    crate::assert_test_mode();
    use super::preferences_checks::click_setting;
    use serde_json::json;
    use std::fs;

    let workspace = std::env::temp_dir().join(format!("desktop-sidecars-{}", std::process::id()));
    let a = workspace.join("first");
    let b = workspace.join("second");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let fixture = three_fixtures().join("pentax-k10d-iso100.pef");
    let original = a.join("first.pef");
    let second = b.join("second.pef");
    fs::copy(&fixture, &original).unwrap();
    fs::copy(&fixture, &second).unwrap();
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: workspace.join("cache"),
        },
    );
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    layout::install(&ui.app, &commands, Some(&catalog), || {});
    let execute = |id, params| commands.execute(id, &params).unwrap();
    let open_settings = || {
        execute("app.settings", json!({}));
        crate::preferences::with_window(|window| {
            window.window().set_size(PhysicalSize::new(720, 860));
        })
        .unwrap();
    };
    let open = |ui: &mut Harness, folder: &Path| {
        library.borrow_mut().open_folder(folder).unwrap();
        browse::show_grid(&ui.app, &library);
        wait_for_grid(ui, &library, 1);
        execute("library.select", json!({"index": 0}));
    };
    let settled =
        |ui: &mut Harness| wait_for(ui, &library, "sidecars", |_, library| library.is_idle());
    let read = |path| raw_loader::read_xmp_sidecar(path).unwrap().descriptive;

    open(&mut ui, &a);
    assert_eq!(library.borrow().inspect_sidecars()["auto_write"], false);
    execute(
        "info.set",
        json!({"field": "title", "value": "From the catalog"}),
    );
    settled(&mut ui);
    let xmp = original.with_extension("xmp");
    assert!(!xmp.exists());
    execute("library.sidecars.save", json!({}));
    settled(&mut ui);
    assert_eq!(read(&original).title.as_deref(), Some("From the catalog"));

    open_settings();
    click_setting("settings.sidecars.auto");
    execute("app.settings", json!({"shown": false}));
    assert!(
        catalog_sqlite::Library::open(&catalog)
            .unwrap()
            .sidecar_settings()
            .unwrap()
            .auto_write
    );
    assert!(
        !catalog_sqlite::Library::open(&workspace.join("other.sqlite3"))
            .unwrap()
            .sidecar_settings()
            .unwrap()
            .auto_write
    );
    let assign = || {
        execute(
            "library.keyword.assign",
            json!({"keywords": "Places > Harbour"}),
        )
    };
    assign();
    settled(&mut ui);
    assert_eq!(read(&original).hierarchical_keywords, ["Places|Harbour"]);
    open(&mut ui, &b);
    assign();
    settled(&mut ui);
    let parent = library.borrow().keyword_named("Places").unwrap().value();
    execute(
        "library.keyword.edit",
        json!({"keyword": parent, "name": "Trips"}),
    );
    settled(&mut ui);
    assert_eq!(read(&original).hierarchical_keywords, ["Trips|Harbour"]);
    assert_eq!(read(&second).hierarchical_keywords, ["Trips|Harbour"]);

    let outside = fs::read_to_string(&xmp)
        .unwrap()
        .replace("From the catalog", "Edited elsewhere")
        .replace(
            "</dc:title>",
            "</dc:title><dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">Outside caption</rdf:li></rdf:Alt></dc:description>",
        );
    fs::write(&xmp, &outside).unwrap();
    execute(
        "library.keyword.edit",
        json!({"keyword": parent, "name": "Coast"}),
    );
    settled(&mut ui);
    assert_eq!(fs::read_to_string(&xmp).unwrap(), outside);
    assert_eq!(read(&second).hierarchical_keywords, ["Coast|Harbour"]);
    assert_eq!(
        library.borrow().inspect_sidecars()["conflicts"],
        json!(["first.pef"])
    );
    assert!(
        ui.app
            .global::<LibraryState>()
            .get_status_label()
            .contains("sidecar conflict")
    );
    execute(
        "library.sidecars.settings",
        json!({"merge_existing": false}),
    );
    execute("library.sidecars.merge_conflicts", json!({}));
    settled(&mut ui);
    assert_eq!(
        library.borrow().inspect_sidecars()["conflicts"],
        json!(["first.pef"]),
        "a denied merge must leave the conflict visible"
    );
    assert_eq!(fs::read_to_string(&xmp).unwrap(), outside);
    execute("library.sidecars.settings", json!({"merge_existing": true}));
    open_settings();
    crate::preferences::with_window(|window| {
        window.window().take_snapshot().unwrap();
        let button = crate::control::widgets::find(window, "settings.sidecars.resolve").unwrap();
        let y = button.point(0.5, 0.5).y;
        assert!(y < 860., "Merge button must fit at the default size: {y}");
    })
    .unwrap();
    click_setting("settings.sidecars.resolve");
    execute("app.settings", json!({"shown": false}));
    settled(&mut ui);
    assert_eq!(read(&original).hierarchical_keywords, ["Coast|Harbour"]);
    assert_eq!(read(&original).title.as_deref(), Some("From the catalog"));
    assert_eq!(read(&original).caption.as_deref(), Some("Outside caption"));
    assert_eq!(
        fs::read_to_string(a.join("first.xmp.pwl-backup")).unwrap(),
        outside
    );

    let title_before = read(&second).title;
    execute(
        "info.set",
        json!({"field": "title", "value": "Undo this title"}),
    );
    settled(&mut ui);
    open(&mut ui, &b);
    execute("edit.undo", json!({}));
    settled(&mut ui);
    assert_eq!(read(&second).title, title_before);
    assert_eq!(fs::read(&original).unwrap(), fs::read(&fixture).unwrap());
    assert_eq!(fs::read(&second).unwrap(), fs::read(&fixture).unwrap());
    library.borrow_mut().shutdown();
    drop(ui);
    fs::remove_dir_all(&workspace).unwrap();
}

/// A save that could not finish (a read-only folder here; a quit or a
/// catalog switch leaves the same mark) is shown as waiting and is made
/// when the library starts again.
#[test]
fn a_waiting_sidecar_is_saved_after_a_restart() {
    crate::assert_test_mode();
    use serde_json::json;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let workspace =
        std::env::temp_dir().join(format!("desktop-sidecar-retry-{}", std::process::id()));
    let folder = workspace.join("photos");
    fs::create_dir_all(&folder).unwrap();
    let fixture = three_fixtures().join("pentax-k10d-iso100.pef");
    let photo = folder.join("later.pef");
    fs::copy(&fixture, &photo).unwrap();
    let catalog = workspace.join("catalog.sqlite3");
    let paths = || library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths());
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    let execute = |id, params| commands.execute(id, &params).unwrap();
    library.borrow_mut().open_folder(&folder).unwrap();
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 1);
    execute("library.select", json!({"index": 0}));
    execute("library.sidecars.settings", json!({"auto_write": true}));

    let writable = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    writable(0o555);
    execute(
        "info.set",
        json!({"field": "title", "value": "Saved later"}),
    );
    wait_for(&mut ui, &library, "failed save", |_, library| {
        library.is_idle()
    });
    let xmp = photo.with_extension("xmp");
    assert!(!xmp.exists());
    let state = library.borrow().inspect_sidecars();
    assert_eq!(state["waiting"], 1, "{state}");
    assert!(
        state["status"]
            .as_str()
            .unwrap()
            .contains("1 sidecar(s) not saved yet"),
        "{state}"
    );
    library.borrow_mut().shutdown();
    drop(library);

    writable(0o755);
    let restarted = super::test_library(&ui, paths());
    wait_for(&mut ui, &restarted, "retried save", |_, library| {
        library.is_idle() && library.inspect_sidecars()["waiting"] == 0
    });
    assert_eq!(
        raw_loader::read_xmp_sidecar(&photo)
            .unwrap()
            .descriptive
            .title
            .as_deref(),
        Some("Saved later")
    );
    assert_eq!(fs::read(&photo).unwrap(), fs::read(&fixture).unwrap());
    restarted.borrow_mut().shutdown();
    drop(ui);
    fs::remove_dir_all(&workspace).unwrap();
}

legacy_checks!(metadata_checks;
    info_panel_shows_the_current_photos_metadata_and_fits_a_13_inch_screen,
    info_panel_edits_metadata_in_the_catalog_and_the_filter_bar_searches_it,
);
