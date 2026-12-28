//! Cmd+Z in a text field after the app rewrote its text (#424's crash):
//! Slint keeps the field's undo history across `text` assignments, so an
//! undo step from before the rewrite can point past the end of the new
//! text and panic. Each field here starts a fresh editor instead.

use super::*;
use crate::control::widgets;
use crate::library;
use develop_settings::ControlId;
use serde_json::json;

fn value(ui: &Harness, id: &str) -> String {
    match widgets::find(&ui.app, id).expect(id).to_json()["value"].clone() {
        serde_json::Value::String(text) => text,
        serde_json::Value::Number(number) => number.as_f64().unwrap_or_default().to_string(),
        _ => String::new(),
    }
}

fn undo(ui: &mut Harness) {
    ui.shortcut(&[Key::Control], 'z');
    ui.render();
}

fn workspace(name: &str) -> (PathBuf, PathBuf, library::LibraryPaths) {
    let workspace =
        std::env::temp_dir().join(format!("desktop-text-undo-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    (workspace, catalog, paths)
}

#[test]
fn export_quality_can_undo_after_it_is_clamped() {
    require_raw_fixtures!(@three);
    let (workspace, catalog, paths) = workspace("export");
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    let _export = export::install(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .open_folder(&three_fixtures())
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    ui.shortcut(&[Key::Control, Key::Shift], 'E');
    ui.render();
    assert!(ui.app.global::<ExportState>().get_dialog_open());
    ui.app.global::<ExportState>().set_quality(90);
    ui.render();

    // 1000 is clamped to 100, and the field shows 100 as it lets go.
    click_widget(&mut ui, "export.quality");
    ui.shortcut(&[Key::Control], 'a');
    type_text(&ui, "1000");
    ui.press_key(Key::Tab);
    ui.render();
    assert_eq!(ui.app.global::<ExportState>().get_quality(), 100);
    assert_eq!(value(&ui, "export.quality"), "100");
    click_widget(&mut ui, "export.quality");
    undo(&mut ui);
    assert_eq!(value(&ui, "export.quality"), "100");

    // The steppers rewrite the text too.
    click_widget(&mut ui, "export.quality");
    ui.shortcut(&[Key::Control], 'a');
    type_text(&ui, "55");
    click_widget(&mut ui, "export.quality.down");
    assert_eq!(ui.app.global::<ExportState>().get_quality(), 54);
    click_widget(&mut ui, "export.quality");
    undo(&mut ui);
    assert_eq!(value(&ui, "export.quality"), "54");

    library.borrow_mut().shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn info_fields_can_undo_after_commit_and_cancel() {
    require_raw_fixtures!(@three);
    let (workspace, catalog, paths) = workspace("info");
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .open_folder(&three_fixtures())
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    ui.press_key(Key::Home);
    ui.editor
        .commands
        .execute("info.edit", &json!({ "on": true }))
        .expect("edit");
    ui.render();

    // Esc puts the stored (empty) caption back.
    click_widget(&mut ui, "info.field.caption");
    type_text(&ui, "never stored");
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(value(&ui, "info.field.caption"), "");
    click_widget(&mut ui, "info.field.caption");
    undo(&mut ui);
    assert_eq!(value(&ui, "info.field.caption"), "");
    ui.press_key(Key::Escape);
    ui.render();

    // Return stores the title trimmed and shows what was stored.
    click_widget(&mut ui, "info.field.title");
    type_text(&ui, "  Harbour  ");
    ui.press_key(Key::Return);
    ui.render();
    assert_eq!(value(&ui, "info.field.title"), "Harbour");
    click_widget(&mut ui, "info.field.title");
    undo(&mut ui);
    assert_eq!(value(&ui, "info.field.title"), "Harbour");
    ui.press_key(Key::Escape);
    ui.render();

    library.borrow_mut().shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn the_search_field_can_undo_after_esc_clears_it() {
    require_raw_fixtures!(@three);
    let (workspace, catalog, paths) = workspace("search");
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .open_folder(&three_fixtures())
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);

    // Esc clears what was typed and keeps the keys.
    click_widget(&mut ui, "filter.search");
    type_text(&ui, "dusk");
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(value(&ui, "filter.search"), "");
    undo(&mut ui);
    assert_eq!(library.borrow().filter().text, "");

    // A search set from elsewhere replaces the field's text.
    type_text(&ui, "harbour");
    assert_eq!(library.borrow().filter().text, "harbour");
    ui.press_key(Key::Return);
    ui.editor
        .commands
        .execute("library.filter", &json!({ "text": "K10D" }))
        .expect("search");
    ui.render();
    assert_eq!(value(&ui, "filter.search"), "K10D");
    click_widget(&mut ui, "filter.search");
    undo(&mut ui);
    assert_eq!(library.borrow().filter().text, "K10D");

    library.borrow_mut().shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn the_preset_filter_can_undo_after_esc_clears_it() {
    require_raw_fixtures!(@three);
    let (workspace, catalog, paths) = workspace("presets");
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    ui.editor
        .presets
        .borrow_mut()
        .set_root(Some(&workspace.join("user")));
    let _installed = install_library(&ui.app, &library, &ui.editor);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: serde_json::Value| commands.execute(id, &params).expect(id);
    run("library.open_folder", json!({ "path": three_fixtures() }));
    wait_for_grid(&mut ui, &library, 3);
    run("library.select", json!({ "index": 0 }));
    run("library.open", serde_json::Value::Null);
    ui.app.set_controls_enabled(true);
    ui.app.set_loading(false);
    ui.app.invoke_focus_current();
    run("develop.set", json!({ ControlId::CONTRAST.as_str(): 40.0 }));
    run("develop.preset.save", json!({ "name": "Punch" }));
    ui.render();

    // Esc clears the filter and gives the keys back.
    click_widget(&mut ui, "preset.filter");
    type_text(&ui, "pu");
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(value(&ui, "preset.filter"), "");
    click_widget(&mut ui, "preset.filter");
    undo(&mut ui);
    assert_eq!(value(&ui, "preset.filter"), "");
    ui.press_key(Key::Escape);
    ui.render();

    // A filter set from elsewhere replaces the field's text.
    click_widget(&mut ui, "preset.filter");
    type_text(&ui, "punch");
    ui.press_key(Key::Escape);
    run("develop.preset.filter", json!({ "text": "pu" }));
    ui.render();
    assert_eq!(value(&ui, "preset.filter"), "pu");
    click_widget(&mut ui, "preset.filter");
    undo(&mut ui);

    library.borrow_mut().shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn the_lut_filter_can_undo_after_esc_clears_it() {
    let (workspace, catalog, _) = workspace("luts");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let cube = image_domain::Lut3d::from_fn(2, |[r, g, b]| [g, b, r])
        .expect("lut")
        .to_cube();
    let file = workspace.join("Provia.cube");
    std::fs::write(&file, &cube).expect("cube");
    let mut ui = Harness::new(&catalog, &source);
    ui.editor.set_data_root(Some(&workspace.join("user")));
    crate::lut::install_panel(&ui.app, &ui.editor);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: serde_json::Value| commands.execute(id, &params).expect(id);
    run("develop.luts.import", json!({ "path": file }));
    run("develop.section", json!({ "section": "luts" }));
    ui.render();
    scroll_panel_to(&mut ui, "lut.filter");

    // Esc clears the filter and gives the keys back.
    click_widget(&mut ui, "lut.filter");
    type_text(&ui, "pro");
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(value(&ui, "lut.filter"), "");
    click_widget(&mut ui, "lut.filter");
    undo(&mut ui);
    assert_eq!(value(&ui, "lut.filter"), "");
    ui.press_key(Key::Escape);
    ui.render();

    // A filter set from elsewhere replaces the field's text.
    click_widget(&mut ui, "lut.filter");
    type_text(&ui, "provia");
    ui.press_key(Key::Escape);
    run("develop.luts.filter", json!({ "text": "pr" }));
    ui.render();
    assert_eq!(value(&ui, "lut.filter"), "pr");
    click_widget(&mut ui, "lut.filter");
    undo(&mut ui);

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
