//! The info overlay's size (#344): Small, Medium (the default) or Large,
//! chosen in Settings ▸ Info Overlay and remembered app-wide. Each size
//! draws larger type, Large's first line larger still, and the overlay
//! never reaches the zoom bar.

use super::info_overlay_checks::overlay_library;
use super::*;
use crate::control::widgets;
use crate::{DevelopInput, InfoOverlayState, OverlaySize, info_overlay, preferences};
use serde_json::json;

/// Metrics.space-md.
const SPACE_MD: f32 = 12.0;

/// Line 1 long enough to reach every size's widest.
const LONG: &str = "{filename} · Alfama rooftops after the rain, looking over the river \
                    towards Almada, with the ferries crossing and the bridge in haze";

struct Drawn {
    /// Line 1's and line 2's heights.
    heights: (f32, f32),
    /// The lines' left and right edges.
    left: f32,
    right: f32,
}

fn drawn(ui: &Harness) -> Drawn {
    let line = |n: u8| {
        widgets::find(&ui.app, &format!("info_overlay.line.{n}"))
            .expect("line")
            .rect()
    };
    let (first, second) = (line(1), line(2));
    Drawn {
        heights: (first.3, second.3),
        left: first.0,
        right: first.0 + first.2,
    }
}

/// The left edge of the zoom bar's first button.
fn zoom_buttons_left(ui: &Harness) -> f32 {
    widgets::list(&ui.app)
        .into_iter()
        .find(|widget| widget.label.as_deref() == Some("Fit"))
        .expect("the zoom bar's Fit button")
        .rect()
        .0
}

fn set_size(ui: &mut Harness, size: &str) -> Drawn {
    let commands = Rc::clone(&ui.editor.commands);
    commands
        .execute("info_overlay.size", &json!({ "size": size }))
        .expect("size");
    ui.render();
    assert_eq!(info_overlay::inspect(&ui.app)["size"], size);
    drawn(ui)
}

#[test]
fn each_overlay_size_draws_larger_and_stays_beside_the_zoom_bar() {
    let (mut ui, library, workspace) = overlay_library("size");
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let path = preferences::path().expect("preferences path");
    ui.press_key(Key::Home);
    ui.key('e');
    // The zoom bar shows once a photo is ready.
    app.global::<DevelopInput>().set_ready(true);
    commands
        .execute("info_overlay.briefly", &json!({ "enabled": false }))
        .expect("always");
    commands
        .execute(
            "info_overlay.template",
            &json!({ "info": 1, "line": 1, "template": LONG }),
        )
        .expect("long line");
    commands
        .execute("view.info_overlay", &json!({ "show": "info1" }))
        .expect("info1");
    ui.render();

    // Medium by default.
    assert_eq!(info_overlay::inspect(&ui.app)["size"], "medium");
    assert_eq!(
        app.global::<InfoOverlayState>().get_size(),
        OverlaySize::Medium
    );
    let viewport = widgets::find(&app, "develop.viewport")
        .expect("viewport")
        .rect();
    let room = |ui: &Harness, drawn: &Drawn| zoom_buttons_left(ui) - SPACE_MD - drawn.right;

    let small = set_size(&mut ui, "small");
    ui.snapshot("info-overlay-size-1-small");
    let medium = set_size(&mut ui, "medium");
    ui.snapshot("info-overlay-size-2-medium");
    let large = set_size(&mut ui, "large");
    ui.snapshot("info-overlay-size-3-large");
    assert!(
        small.heights.1 < medium.heights.1 && medium.heights.1 < large.heights.1,
        "the type grows: {:?} {:?} {:?}",
        small.heights,
        medium.heights,
        large.heights
    );
    // Thomas's steps: 11, 14 and 18 px, so clearly bigger each time.
    let (medium_step, large_step) = (
        medium.heights.1 / small.heights.1,
        large.heights.1 / small.heights.1,
    );
    assert!(
        medium_step >= 1.2 && large_step >= 1.5,
        "Medium and Large are clearly larger: {medium_step:.2}x {large_step:.2}x"
    );
    assert!(
        large.heights.0 > large.heights.1,
        "Large's first line is larger still: {:?}",
        large.heights
    );
    // Small is the original look: at most 480 px, as before #344.
    assert!(small.right - small.left <= 480.0, "{}", small.right);
    assert!(
        medium.right - medium.left > small.right - small.left,
        "Medium is wider"
    );
    assert!(large.right - large.left <= 1130.0);
    for (name, drawn) in [("small", &small), ("medium", &medium), ("large", &large)] {
        eprintln!(
            "{name}: lines {:?}, {:.1} px wide, {:.1} px before the Fit button",
            drawn.heights,
            drawn.right - drawn.left,
            room(&ui, drawn)
        );
    }
    // The whole card, with its padding: Metrics.space-sm in proportion to
    // the type (11, 14 and 18 px).
    let card = |drawn: &Drawn, font: f32| drawn.right - drawn.left + 2.0 * 8.0 * font / 11.0;
    assert!(
        card(&large, 18.0) >= card(&medium, 14.0) - 0.5,
        "Large is no narrower: {} {}",
        card(&large, 18.0),
        card(&medium, 14.0)
    );
    for (name, drawn) in [("small", &small), ("medium", &medium), ("large", &large)] {
        // The card's padding is beyond the lines' edge.
        assert!(
            room(&ui, drawn) >= 11.0,
            "{name} leaves room before the zoom bar: {}",
            room(&ui, drawn)
        );
        assert!(drawn.left > viewport.0, "{name} starts in the viewport");
    }

    // A narrow window: Large shrinks to the room beside the zoom bar.
    ui.resize(760, HEIGHT);
    let narrow = drawn(&ui);
    assert!(
        narrow.right - narrow.left < large.right - large.left,
        "narrower in a narrow window"
    );
    assert!(room(&ui, &narrow) >= 11.0, "{}", room(&ui, &narrow));
    ui.snapshot("info-overlay-size-4-large-narrow");
    ui.resize(WIDTH, HEIGHT);

    // Settings ▸ Info Overlay: the buttons choose it, the preview grows
    // with it, and the file keeps it.
    commands
        .execute("app.settings", &json!({}))
        .expect("settings");
    size_settings();
    let click = |id: &str| {
        preferences::with_window(|window| {
            window.window().take_snapshot().expect("render Settings");
            let at = widgets::find(window, id).expect(id).point(0.5, 0.5);
            for (_, event) in widgets::click(at, PointerEventButton::Left) {
                window.window().dispatch_event(event);
            }
        })
        .expect("Settings");
    };
    let preview_height = || {
        preferences::with_window(|window| {
            window.window().take_snapshot().expect("render Settings");
            widgets::find(window, "settings.info1.preview")
                .expect("preview")
                .rect()
                .3
        })
        .expect("Settings")
    };
    let checked = |id: &str| {
        preferences::with_window(|window| {
            window.window().take_snapshot().expect("render Settings");
            widgets::find(window, id).expect(id).to_json()["checked"] == true
        })
        .expect("Settings")
    };
    assert_eq!(preferences::inspect()["info_overlay"]["size"], "large");
    assert!(checked("settings.overlay.size.large"));
    let large_preview = preview_height();
    click("settings.overlay.size.small");
    assert_eq!(info_overlay::inspect(&ui.app)["size"], "small");
    assert_eq!(preferences::inspect()["info_overlay"]["size"], "small");
    assert!(checked("settings.overlay.size.small"));
    assert!(!checked("settings.overlay.size.large"));
    assert!(preview_height() < large_preview, "the preview shrinks");
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("overlay.size=small\n")
    );
    ui.render();
    assert_eq!(drawn(&ui).heights, small.heights, "the overlay follows");
    click("settings.overlay.size.medium");
    assert_eq!(preferences::inspect()["info_overlay"]["size"], "medium");
    if let Some(prefix) = std::env::var_os("PHOTO_WORKFLOW_UI_SNAPSHOT") {
        preferences::with_window(|window| {
            let frame = window.window().take_snapshot().expect("snapshot");
            let path = format!(
                "{}-settings-info-overlay-size.png",
                PathBuf::from(prefix).display()
            );
            crate::control::write_png(Path::new(&path), &frame).unwrap();
        });
    }
    assert!(
        commands
            .execute("info_overlay.size", &json!({ "size": "huge" }))
            .is_err()
    );

    commands
        .execute("app.settings", &json!({ "shown": false }))
        .expect("close");
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
