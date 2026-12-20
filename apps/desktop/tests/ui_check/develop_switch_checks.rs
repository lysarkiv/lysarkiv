use develop_settings::SectionSwitch;
use serde_json::json;

use super::*;
use crate::control::widgets;

#[test]
fn develop_switch_retains_values_and_undo_and_reopen_restore_the_state() {
    let dir = std::env::temp_dir().join(format!("pwl-develop-switch-{}", std::process::id()));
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
    let heading = "develop.section.light";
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

    ui.editor
        .commands
        .execute("develop.solo_section", &json!({"section": "tone_curve"}))
        .unwrap();
    ui.render();
    assert_eq!(ui.app.get_undo_label(), "Undo Solo Tone Curve");
    let solo = |ui: &Harness| {
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .is_solo(SectionSwitch::ToneCurve)
    };
    assert!(solo(&ui));
    scroll_panel_to(&mut ui, "develop.switch.tone_curve");
    assert!(widget_checked(&ui, "develop.switch.tone_curve"));
    ui.editor.undo();
    ui.render();
    assert!(!solo(&ui), "undo brings back the state before");
    scroll_panel_to(&mut ui, id);
    assert!(!widget_checked(&ui, id), "Light stays off after the undo");
    drop(ui);

    let reopened = EditController::open(&catalog, &source);
    let adjustments = &reopened.document().committed().adjustments;
    assert_eq!(adjustments.light.exposure_ev, 1.5);
    assert!(!adjustments.section_enabled(SectionSwitch::Light));
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
