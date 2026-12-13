use super::*;
use crate::control::widgets;
use serde_json::json;

#[test]
fn filmstrip_size_reaches_its_maximum_at_fractional_window_limits() {
    let workspace =
        std::env::temp_dir().join(format!("desktop-filmstrip-limit-{}", std::process::id()));
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    ui.app.global::<LibraryState>().set_active(false);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});

    for height in (898..=918).chain([2000]) {
        // The headless backend draws a 40 px menu above the window's content.
        ui.resize(1440, height + 40);
        ui.editor
            .commands
            .execute(
                "view.pane_size",
                &json!({ "pane": "filmstrip", "size": 2000 }),
            )
            .expect("resize filmstrip");
        ui.render();
        let strip = &layout::inspect(&ui.app)["panes"]["filmstrip"];
        assert_eq!(strip["size"], strip["max"], "height {height}: {strip}");
        let expected = (height as f32 * 0.35).min(536.0).floor();
        assert_eq!(strip["max"], json!(expected), "height {height}");
        let (_, _, _, shown_height) = widgets::find(&ui.app, "filmstrip")
            .expect("filmstrip")
            .rect();
        let label_height = ui.app.global::<LibraryMetrics>().get_strip_label_height();
        assert_eq!(
            shown_height + label_height,
            expected,
            "rendered at height {height}"
        );
        assert!(
            strip["thumbnail"].as_f64().expect("thumbnail") <= 512.0,
            "height {height}: {strip}"
        );
        let saved = std::fs::read_to_string(layout::Layout::path_for(&catalog)).expect("layout");
        assert!(
            saved.contains(&format!("develop.filmstrip_height={expected}")),
            "{saved}"
        );
        layout::sync(&ui.app);
        assert_eq!(
            layout::inspect(&ui.app)["panes"]["filmstrip"]["size"],
            strip["max"],
            "reapplying the saved size at height {height}"
        );
    }

    ui.resize(1440, 898 + 40);
    ui.editor
        .commands
        .execute("view.pane_size", &json!({ "pane": "filmstrip" }))
        .expect("reset filmstrip");
    ui.render();
    drag_widget(&mut ui, "splitter.filmstrip", (0.0, -2000.0), |ui| {
        assert_eq!(ui.app.get_filmstrip_shown_height(), 314.0, "live drag");
    });
    let strip = &layout::inspect(&ui.app)["panes"]["filmstrip"];
    assert_eq!(strip["size"], strip["max"], "after releasing the splitter");
    assert_eq!(strip["size"], 314.0);

    // At a fractional display scale, the thumbnail cap can be fractional too.
    ui.set_scale(2.5);
    ui.editor
        .commands
        .execute(
            "view.pane_size",
            &json!({ "pane": "filmstrip", "size": 2000 }),
        )
        .expect("resize at fractional scale");
    ui.render();
    let strip = &layout::inspect(&ui.app)["panes"]["filmstrip"];
    assert_eq!(strip["size"], strip["max"], "{strip}");
    assert_eq!(strip["max"], 228.0);
    assert!(strip["thumbnail"].as_f64().expect("thumbnail") * 2.5 <= 512.0);
    drop(ui);
    std::fs::remove_dir_all(&workspace).expect("remove workspace");
}
