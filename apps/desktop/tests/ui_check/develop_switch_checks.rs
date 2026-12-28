use develop_settings::SectionSwitch;
use serde_json::json;

use super::*;
use crate::control::widgets;

#[test]
fn develop_switch_retains_values_and_undo_and_reopen_restore_the_state() {
    let dir = std::env::temp_dir().join(format!("lysarkiv-develop-switch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();
    let catalog = dir.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    ui.editor
        .commands
        .execute("develop.set", &json!({"light.exposure": 1.5}))
        .unwrap();

    let id = "develop.switch.light";
    scroll_panel_to(&mut ui, id);
    // The switch shows on the heading's hover or focus, or while the
    // section is off; a changed section alone does not show it (#379).
    let heading = "develop.section.light";
    let drawn = |ui: &mut Harness, over: Option<&str>| {
        let (x, y) = over.map_or((10.0, 10.0), |over| {
            let point = widgets::find(&ui.app, over).unwrap().point(0.5, 0.5);
            (point.x, point.y)
        });
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
        ui.wait(400);
        ui.render();
        let (left, top, width, height) = widgets::find(&ui.app, id).unwrap().rect();
        let (left, top) = (left as u32, top as u32);
        let blank = ui.pixel(left, top);
        (left..left + width as u32)
            .any(|x| (top..top + height as u32).any(|y| ui.pixel(x, y) != blank))
    };
    assert!(!drawn(&mut ui, None), "a changed section's switch hides");
    assert!(
        drawn(&mut ui, Some(heading)),
        "it shows on the heading's hover"
    );
    drawn(&mut ui, None);
    let expanded =
        |ui: &Harness| widgets::find(&ui.app, heading).unwrap().to_json()["expanded"].clone();
    let was_expanded = expanded(&ui);
    assert!(widget_checked(&ui, id));
    assert!(widgets::find(&ui.app, "develop.switch.histogram").is_err());
    ui.snapshot("light-on");
    click_widget(&mut ui, id);
    assert!(!widget_checked(&ui, id));
    assert_eq!(
        expanded(&ui),
        was_expanded,
        "switch does not fold the header"
    );
    assert_eq!(ui.exposure(), 1.5, "the slider keeps its value");
    assert_eq!(ui.app.get_undo_label(), "Undo Turn off Light");
    ui.snapshot("light-off");

    ui.editor.undo();
    ui.render();
    assert!(widget_checked(&ui, id));
    ui.editor.redo();
    ui.render();
    assert!(!widget_checked(&ui, id));
    drop(ui);

    let reopened = EditController::open(&catalog, &source);
    let adjustments = &reopened.document().committed().adjustments;
    assert_eq!(adjustments.light.exposure_ev, 1.5);
    assert!(!adjustments.section_enabled(SectionSwitch::Light));
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
