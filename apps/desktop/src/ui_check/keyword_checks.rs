use super::*;

/// The keyword tree (#228 step 2): Add Keywords… (Cmd-K) with `>` paths
/// and pasted `|` paths, the KEYWORDS section's counts and checkboxes, a
/// keyword as the source (its subtree), the Info field, rename, move,
/// merge, delete and purge as undo steps, Danish-aware names, the
/// sidebar's filter and the 13" fit.
pub(super) fn keyword_tree_sidebar_dialogs_and_undo() {
    use crate::control::widgets;
    use serde_json::{Value, json};

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-keywords-check-{}", std::process::id()));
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
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let sidebar = app.global::<CollectionState>();
    let keywords = app.global::<KeywordState>();
    let commands = Rc::clone(&ui.editor.commands);
    let ids = grid_ids(&library);
    let rows = || -> Vec<Value> {
        library.borrow().inspect_collections()["sidebar"]["rows"]
            .as_array()
            .expect("rows")
            .clone()
    };
    let row = |key: &str| -> Value {
        rows()
            .into_iter()
            .find(|row| row["key"] == key)
            .unwrap_or(Value::Null)
    };
    let index_of = |key: &str| -> i32 {
        let index = rows()
            .iter()
            .position(|row| row["key"] == key)
            .unwrap_or_else(|| panic!("no row {key}"));
        i32::try_from(index).expect("index")
    };
    let count = |key: &str| row(key)["count"].as_str().unwrap_or_default().to_owned();
    let id = |path: &str| -> i64 {
        library
            .borrow()
            .keyword_named(path)
            .unwrap_or_else(|error| panic!("{error}"))
            .value()
    };
    let key = |path: &str| format!("keyword.{}", id(path));
    let paths_of =
        |index: usize| -> Vec<String> { library.borrow().info_keyword_paths(&ids[index]) };
    let source = || library.borrow().inspect_collections()["source"].clone();
    let steps = |ui: &Harness| ui.app.global::<CullState>().get_undo_label().to_string();
    let shown_keywords = || -> Vec<String> {
        rows()
            .iter()
            .filter(|row| row["kind"] == "keyword")
            .map(|row| row["name"].as_str().unwrap_or_default().to_owned())
            .collect()
    };

    // KEYWORDS is there, empty, with nothing to check.
    widgets::find(&app, "sidebar.section.keywords").expect("KEYWORDS");
    assert_eq!(row("section.keywords")["expanded"], true);
    assert!(shown_keywords().is_empty());

    // Cmd-K on the first photo: a typed `>` path makes every level, and
    // the levels open so it shows.
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Control], 'k');
    ui.render();
    assert_eq!(keywords.get_dialog(), "add");
    assert_eq!(keywords.get_dialog_note(), "To this photo");
    widgets::find(&app, "keyword.add.field").expect("the field");
    type_text(&ui, "Places > Denmark > Copenhagen");
    ui.render();
    ui.snapshot("keywords-1-add");
    ui.press_key(Key::Return);
    ui.render();
    assert_eq!(keywords.get_dialog(), "");
    assert_eq!(paths_of(0), ["Places › Denmark › Copenhagen"]);
    assert_eq!(shown_keywords(), ["Places", "Denmark", "Copenhagen"]);
    assert_eq!(row(&key("Copenhagen"))["depth"], 3);
    // The second photo: completion by name offers the existing level.
    ui.press_key(Key::RightArrow);
    ui.shortcut(&[Key::Control], 'k');
    ui.render();
    type_text(&ui, "Den");
    ui.render();
    assert_eq!(
        keywords.get_suggestions().iter().collect::<Vec<_>>(),
        ["Denmark"]
    );
    ui.press_key(Key::Tab);
    ui.render();
    assert_eq!(keywords.get_add_text(), "Denmark, ");
    keywords.set_add_text("Places > Denmark > Aarhus".into());
    keywords.invoke_dialog_confirm();
    assert_eq!(paths_of(1), ["Places › Denmark › Aarhus"]);
    // A pasted Lightroom-style `|` path, from the control channel.
    ui.press_key(Key::End);
    commands
        .execute(
            "library.keyword.assign",
            &json!({ "keywords": "People|Thomas, to print" }),
        )
        .expect("assign");
    assert_eq!(paths_of(2), ["People › Thomas", "to print"]);
    assert_eq!(steps(&ui), "Undo Add Keywords");

    // Counts include the levels below, each photo once.
    assert_eq!(count(&key("Places")), "2");
    assert_eq!(count(&key("Denmark")), "2");
    assert_eq!(count(&key("Copenhagen")), "1");
    assert_eq!(count(&key("People")), "1");

    // A click on Denmark shows the photos with it or a keyword below it.
    let denmark = key("Denmark");
    click_id(&mut ui, &format!("sidebar.{denmark}"));
    wait_for_grid(&mut ui, &library, 2);
    assert_eq!(source()["kind"], "keyword");
    assert_eq!(source()["name"], "Denmark");
    assert_eq!(row(&denmark)["current"], true);
    assert_eq!(grid_ids(&library), ids[..2]);
    ui.snapshot("keywords-2-denmark");
    // And from the control channel.
    commands
        .execute(
            "library.source",
            &json!({ "kind": "keyword", "id": id("Copenhagen") }),
        )
        .expect("keyword source");
    wait_for_grid(&mut ui, &library, 1);
    commands
        .execute("library.source", &json!({ "kind": "all" }))
        .expect("all");
    wait_for_grid(&mut ui, &library, 3);
    // The filter bar's keyword chip matches the subtree too.
    commands
        .execute(
            "library.filter",
            &json!({ "keyword": "Places", "on": true }),
        )
        .expect("keyword filter");
    assert_eq!(library.borrow().shown_count(), 2);
    commands
        .execute("library.filter", &json!({ "clear": true }))
        .expect("clear");
    assert_eq!(library.borrow().shown_count(), 3);

    // The checkboxes show the selection's: all, some or none (a keyword
    // below counts).
    ui.press_key(Key::Home);
    ui.render();
    assert_eq!(row(&key("Copenhagen"))["check"], "all");
    assert_eq!(row(&denmark)["check"], "all");
    assert_eq!(row(&key("Aarhus"))["check"], "none");
    widgets::find(&app, &format!("sidebar.check.{denmark}")).expect("checkbox");
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.render();
    assert_eq!(row(&key("Copenhagen"))["check"], "some");
    assert_eq!(row(&denmark)["check"], "all");
    // Ticking Aarhus gives it to both; one undo step.
    let aarhus = key("Aarhus");
    click_id(&mut ui, &format!("sidebar.check.{aarhus}"));
    ui.render();
    assert_eq!(row(&aarhus)["check"], "all");
    assert_eq!(count(&aarhus), "2");
    // Only the photo without it changed.
    assert_eq!(steps(&ui), "Undo Assign Aarhus");
    // Unticking Denmark takes it and the keywords below off both.
    keywords.invoke_check(index_of(&denmark));
    assert_eq!(row(&denmark)["check"], "none");
    assert!(paths_of(0).is_empty() && paths_of(1).is_empty());
    assert_eq!(count(&denmark), "0");
    assert_eq!(row(&denmark)["dimmed"], true);
    ui.shortcut(&[Key::Control], 'z');
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(paths_of(0), ["Places › Denmark › Copenhagen"]);
    assert_eq!(paths_of(1), ["Places › Denmark › Aarhus"]);

    // The Info field: names, a `>` path, and a name in two places asks
    // for its path.
    ui.press_key(Key::Home);
    commands
        .execute(
            "info.set",
            &json!({ "field": "keywords", "value": "Copenhagen, People > Georgia" }),
        )
        .expect("info.set");
    assert_eq!(
        paths_of(0),
        ["Places › Denmark › Copenhagen", "People › Georgia"]
    );
    commands
        .execute(
            "library.keyword.new",
            &json!({ "path": "Places > Georgia" }),
        )
        .expect("Places > Georgia");
    // A name listed on the photo is that keyword.
    commands
        .execute(
            "info.set",
            &json!({ "field": "keywords", "value": "Copenhagen, Georgia" }),
        )
        .expect("the listed Georgia");
    assert_eq!(
        paths_of(0),
        ["Places › Denmark › Copenhagen", "People › Georgia"]
    );
    ui.press_key(Key::RightArrow);
    let error = commands
        .execute(
            "info.set",
            &json!({ "field": "keywords", "value": "Aarhus, Georgia" }),
        )
        .expect_err("Georgia is in two places");
    assert!(error.to_string().contains("type its path"), "{error}");
    assert_eq!(paths_of(1), ["Places › Denmark › Aarhus"]);
    ui.press_key(Key::Home);
    let report = library.borrow().info_report().expect("info");
    assert_eq!(
        report["keywords"],
        json!(["Places › Denmark › Copenhagen", "People › Georgia"])
    );

    // Names are unique among siblings ignoring case, æøå included.
    commands
        .execute("library.keyword.new", &json!({ "path": "Places > Ærø" }))
        .expect("Ærø");
    let taken = commands
        .execute("library.keyword.new", &json!({ "path": "Places > ærø" }))
        .expect_err("the same name");
    assert!(taken.to_string().contains("already"), "{taken}");

    // Rename… from the context menu: one undo step, and the photos follow.
    let copenhagen = key("Copenhagen");
    sidebar.invoke_row_action(index_of(&copenhagen), "rename-keyword".into());
    ui.render();
    assert_eq!(keywords.get_dialog(), "rename");
    assert_eq!(keywords.get_name(), "Copenhagen");
    ui.snapshot("keywords-3-rename");
    keywords.set_name("København".into());
    keywords.invoke_dialog_confirm();
    assert_eq!(keywords.get_dialog(), "");
    assert_eq!(paths_of(0)[0], "Places › Denmark › København");
    assert_eq!(steps(&ui), "Undo Rename Copenhagen to København");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(paths_of(0)[0], "Places › Denmark › Copenhagen");

    // Move to…: the list leaves out the keyword and those below it; Top
    // Level first.
    sidebar.invoke_row_action(index_of(&denmark), "move-keyword".into());
    ui.render();
    assert_eq!(keywords.get_dialog(), "move");
    let picks = library.borrow().inspect_keywords()["dialog"]["picks"].clone();
    assert_eq!(picks[0], "Top Level");
    assert!(
        !picks
            .as_array()
            .expect("picks")
            .iter()
            .any(|pick| pick == "Copenhagen")
    );
    keywords.invoke_pick_filter("peop".into());
    ui.render();
    assert_eq!(
        library.borrow().inspect_keywords()["dialog"]["picks"],
        json!(["People"])
    );
    keywords.invoke_pick_choose(0);
    assert_eq!(keywords.get_dialog(), "");
    assert_eq!(paths_of(0)[0], "People › Denmark › Copenhagen");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(paths_of(0)[0], "Places › Denmark › Copenhagen");

    // Edit Keyword…: synonyms and the export flags, kept; 🔒 when it is
    // left out of exports.
    commands
        .execute(
            "library.keyword.edit",
            &json!({ "keyword": id("to print"), "export": false, "synonyms": "print, ud" }),
        )
        .expect("edit");
    assert_eq!(row(&key("to print"))["locked"], true);
    commands
        .execute(
            "library.keyword.edit",
            &json!({ "keyword": id("to print") }),
        )
        .expect("dialog");
    ui.render();
    assert_eq!(keywords.get_dialog(), "edit");
    assert_eq!(keywords.get_synonyms(), "print, ud");
    assert!(!keywords.get_export() && keywords.get_export_parents());
    widgets::find(&app, "keyword.dialog.export").expect("Include on export");
    ui.snapshot("keywords-4-edit");
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(keywords.get_dialog(), "");

    // Merge Into…: Kbh's photos go to Copenhagen, and its name becomes a
    // synonym.
    ui.press_key(Key::End);
    commands
        .execute(
            "library.keyword.assign",
            &json!({ "keywords": "Places > Denmark > Kbh" }),
        )
        .expect("Kbh");
    commands
        .execute(
            "library.keyword.merge",
            &json!({ "keyword": id("Kbh"), "into": id("Copenhagen") }),
        )
        .expect("merge");
    assert!(paths_of(2).contains(&"Places › Denmark › Copenhagen".to_owned()));
    assert!(library.borrow().keyword_named("Kbh").is_err());
    assert_eq!(count(&copenhagen), "2");
    let tree = library.borrow().inspect_keywords()["tree"].clone();
    let found = tree.to_string();
    assert!(found.contains("\"Kbh\""), "a synonym: {found}");
    // The search field finds it by the synonym.
    commands
        .execute("library.filter", &json!({ "text": "kbh" }))
        .expect("search");
    assert!(
        app.global::<LibraryState>()
            .get_keyword_suggestions()
            .iter()
            .any(|label| label == "Copenhagen")
    );
    commands
        .execute("library.filter", &json!({ "clear": true }))
        .expect("clear");
    ui.shortcut(&[Key::Control], 'z');
    assert!(library.borrow().keyword_named("Kbh").is_ok());

    // Delete… asks with the counts; with Denmark shown, All Photos shows
    // after. Undo puts it all back.
    click_id(&mut ui, &format!("sidebar.{denmark}"));
    wait_for_grid(&mut ui, &library, 3);
    sidebar.invoke_row_action(index_of(&denmark), "delete-keyword".into());
    ui.render();
    assert_eq!(keywords.get_dialog(), "delete");
    assert!(
        keywords.get_dialog_note().contains("3 keywords below it"),
        "{}",
        keywords.get_dialog_note()
    );
    keywords.invoke_dialog_confirm();
    library.borrow_mut().drain();
    assert!(library.borrow().keyword_named("Denmark").is_err());
    assert_eq!(source()["kind"], "all");
    assert!(paths_of(0).iter().all(|path| !path.contains("Denmark")));
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(paths_of(1), ["Places › Denmark › Aarhus"]);

    // Purge Unused Keywords: the keywords no photo has.
    commands
        .execute("library.keyword.new", &json!({ "path": "Unused" }))
        .expect("unused");
    assert_eq!(row(&key("Unused"))["dimmed"], true);
    commands
        .execute("library.keyword.purge", &json!({}))
        .expect("purge");
    assert!(library.borrow().keyword_named("Unused").is_err());
    assert!(library.borrow().keyword_named("Places > Georgia").is_err());
    assert!(library.borrow().keyword_named("Places").is_ok());
    ui.shortcut(&[Key::Control], 'z');
    assert!(library.borrow().keyword_named("Unused").is_ok());

    // The sidebar's filter: matches and the levels above them.
    sidebar.invoke_row_action(index_of("section.keywords"), "filter-keywords".into());
    ui.render();
    widgets::find(&app, "sidebar.keywords.filter").expect("filter field");
    type_text(&ui, "aar");
    ui.render();
    assert_eq!(shown_keywords(), ["Places", "Denmark", "Aarhus"]);
    ui.snapshot("keywords-5-filter");
    commands
        .execute("library.keyword.filter", &json!({ "shown": false }))
        .expect("hide");
    assert!(shown_keywords().len() > 3);

    // On a 13" MacBook the keyword rows fit beside the grid.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(1440.0, 891.0));
    // (Laid out, not drawn: the software buffer keeps the harness's size.)
    for id in [
        "sidebar.section.keywords".to_owned(),
        format!("sidebar.{denmark}"),
        format!("sidebar.check.{denmark}"),
    ] {
        let (x, y, width, height) = widgets::find(&app, &id)
            .unwrap_or_else(|error| panic!("{error}"))
            .rect();
        assert!(
            x >= 0.0 && y >= 0.0 && x + width <= 1440.0 && y + height <= 891.0,
            "{id} at {:?}",
            (x, y, width, height)
        );
    }
    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(keyword_checks;
    keyword_tree_sidebar_dialogs_and_undo,
);
