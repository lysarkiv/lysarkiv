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

/// Resizes the window to `width` by `height` physical pixels at its
/// current scale, with a buffer to draw it in.
fn resize_physical(ui: &mut Harness, width: u32, height: u32) {
    ui.window.set_size(slint::PhysicalSize::new(width, height));
    ui.size = (width, height);
    ui.pixels = vec![Default::default(); (width * height) as usize];
    ui.render();
}

fn side_reaches_max(ui: &mut Harness, catalog: &std::path::Path, expected: f32, label: &str) {
    ui.editor
        .commands
        .execute("view.pane_size", &json!({ "pane": "side" }))
        .expect("reset side panel");
    ui.render();
    drag_widget(ui, "splitter.side", (-2000.0, 0.0), |_| {});
    let side = &layout::inspect(&ui.app)["panes"]["side"];
    assert_eq!(side["size"], side["max"], "{label}: dragged {side}");
    assert_eq!(side["max"], json!(expected), "{label}");
    assert_eq!(ui.app.get_side_panel_width(), expected, "{label}: shown");
    let saved = std::fs::read_to_string(layout::Layout::path_for(catalog)).expect("layout");
    assert!(
        saved.contains(&format!("develop.side_width={expected}")),
        "{label}: {saved}"
    );

    ui.editor
        .commands
        .execute("view.pane_size", &json!({ "pane": "side" }))
        .expect("reset side panel");
    ui.editor
        .commands
        .execute("view.pane_size", &json!({ "pane": "side", "size": 2000 }))
        .expect("resize side panel");
    ui.render();
    let side = &layout::inspect(&ui.app)["panes"]["side"];
    assert_eq!(side["size"], side["max"], "{label}: view.pane_size {side}");
    let saved = std::fs::read_to_string(layout::Layout::path_for(catalog)).expect("layout");
    assert!(
        saved.contains(&format!("develop.side_width={expected}")),
        "{label}: {saved}"
    );
}

#[test]
fn side_panel_size_reaches_its_maximum_at_fractional_window_limits() {
    let workspace = std::env::temp_dir().join(format!("desktop-side-limit-{}", std::process::id()));
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    ui.app.global::<LibraryState>().set_active(false);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});

    // 40% of these widths is 400.4, 400.8, 401.2, 401.6 and 448 px.
    for width in [1001, 1002, 1003, 1004, 1120] {
        ui.resize(width, 760);
        let expected = (width as f32 * 0.4).min(560.0).floor();
        side_reaches_max(&mut ui, &catalog, expected, &format!("width {width}"));
    }

    // At 2.5x, 2503 and 2510 physical px are 1001.2 and 1004 logical px.
    ui.set_scale(2.5);
    for (physical, expected) in [(2503, 400.0), (2510, 401.0)] {
        let height = ui.size.1;
        resize_physical(&mut ui, physical, height);
        side_reaches_max(
            &mut ui,
            &catalog,
            expected,
            &format!("{physical} px at 2.5x"),
        );
    }
    drop(ui);
    std::fs::remove_dir_all(&workspace).expect("remove workspace");
}
