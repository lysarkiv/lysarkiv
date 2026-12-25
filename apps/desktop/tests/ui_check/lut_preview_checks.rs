use super::*;
use crate::control::widgets;
use image_domain::Lut3d;
use serde_json::json;

#[test]
fn lut_preview_keeps_rows_under_the_pointer() {
    crate::assert_test_mode();
    let dir = std::env::temp_dir().join(format!("desktop-lut-preview-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("workspace");
    let source = dir.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = dir.join("catalog.sqlite3");
    let cube = dir.join("Channel Swap.cube");
    let swap = Lut3d::from_fn(2, |[r, g, b]| [b, g * 0.75, r])
        .expect("LUT")
        .to_cube();
    std::fs::write(&cube, &swap).expect("cube");
    let chosen = develop_settings::luts::id_of(swap.as_bytes());

    let mut ui = Harness::new(&catalog, &source);
    ui.editor.set_data_root(Some(&dir.join("user")));
    crate::lut::install_panel(&ui.app, &ui.editor);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let run = |id, params| ui.editor.commands.execute(id, &params).expect(id);
    run("develop.luts.import", json!({ "path": cube }));
    run(
        "develop.section",
        json!({ "section": "luts", "expanded": true }),
    );
    let row_id = "lut.row.1";
    let spot = scroll_panel_to(&mut ui, row_id).point(0.3, 0.5);
    let app = ui.app.clone_strong();
    let positions = || {
        ["lut.filter", "lut.group.0", row_id].map(|id| widgets::find(&app, id).expect(id).rect())
    };
    let before = positions();
    let steps = ui.steps();
    let assert_preview = |ui: &Harness| {
        let edits = ui.editor.edits.borrow();
        assert_eq!(edits.lut().id.as_deref(), Some(chosen.as_str()));
        assert!(edits.committed_lut().is_default());
        assert_eq!(ui.steps(), steps);
        assert_eq!(positions(), before, "preview must not move the LUT list");
        assert!(widgets::find(&app, "develop.lut.input").is_err());
        assert!(widgets::find(&app, "slider.lut.strength").is_err());
    };
    let assert_restored = |ui: &Harness| {
        assert!(ui.editor.edits.borrow().lut().is_default());
        assert_eq!(ui.steps(), steps);
        assert_eq!(positions(), before);
    };

    ui.dispatch(WindowEvent::PointerMoved { position: spot });
    ui.render();
    ui.wait(200);
    ui.render();
    assert_preview(&ui);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(5.0, 5.0),
    });
    ui.render();
    assert_restored(&ui);

    let filter = widgets::find(&app, "lut.filter").expect("filter");
    let point = filter.point(0.3, 0.5);
    ui.click(point.x, point.y);
    ui.press_key(Key::DownArrow);
    ui.press_key(Key::DownArrow);
    ui.render();
    assert_preview(&ui);
    ui.press_key(Key::Escape);
    ui.render();
    assert_restored(&ui);

    ui.dispatch(WindowEvent::PointerMoved { position: spot });
    ui.render();
    ui.wait(200);
    ui.render();
    assert_preview(&ui);
    ui.click(spot.x, spot.y);
    ui.render();
    assert_eq!(
        ui.editor.edits.borrow().committed_lut().id.as_deref(),
        Some(chosen.as_str())
    );
    assert_eq!(ui.steps(), (steps.0 + 1, steps.1 + 1));
    assert!(widgets::find(&app, "develop.lut.input").is_ok());
    drop(app);
    drop(ui);
    std::fs::remove_dir_all(dir).expect("remove workspace");
}
