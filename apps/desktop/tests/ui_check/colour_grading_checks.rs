//! Colour Grading (#267) on the real window: its heading collapsed at
//! first between the Tone Curve and Calibration, the range buttons
//! filtering the rows to one range beside Blending and Balance, the hue
//! tracks, and the collapsed heading naming the tinted ranges.

use std::rc::Rc;

use serde_json::{Value, json};
use slint::Model;

use super::{Harness, click_widget, scroll_panel_to};
use crate::control::widgets;
use crate::layout;

/// The grading sliders shown, by id.
fn grading_rows(ui: &Harness) -> Vec<String> {
    widgets::list(&ui.app)
        .into_iter()
        .filter(|widget| widget.id.starts_with("slider.color_grading."))
        .map(|widget| widget.id)
        .collect()
}

/// The row's own name for `control`, whether the view filters it out, and
/// whether its track shows the hues.
fn row(ui: &Harness, control: &str) -> (String, bool, bool) {
    let row = ui
        .app
        .get_controls()
        .iter()
        .find(|row| row.id == control)
        .expect(control);
    (
        row.short_label.to_string(),
        row.filtered,
        row.track == "hue",
    )
}

#[test]
fn colour_grading_shows_one_range_and_names_the_tinted_ones() {
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv267-grading-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let inspect = |ui: &Harness| ui.editor.inspect_grading();
    ui.render();

    // Collapsed at first, between the Tone Curve and Calibration.
    let heading = scroll_panel_to(&mut ui, "develop.section.color_grading").to_json();
    assert_eq!(
        (&heading["label"], &heading["expanded"]),
        (&"COLOUR GRADING".into(), &false.into()),
        "{heading}"
    );
    assert!(grading_rows(&ui).is_empty());
    let top = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect().1;
    assert!(
        top(&ui, "develop.section.tone_curve") < top(&ui, "develop.section.color_grading")
            && top(&ui, "develop.section.color_grading") < top(&ui, "develop.section.calibration"),
        "the Tone Curve, then Colour Grading, then Calibration"
    );
    run(
        "develop.section",
        json!({ "section": "color_grading", "expanded": true }),
    )
    .expect("open");
    ui.render();

    // Shadows at first: its Hue, Saturation and Luminance, then Blending
    // and Balance; the hue's track shows the hues.
    scroll_panel_to(&mut ui, "develop.color_grading.range.shadows");
    assert_eq!(inspect(&ui)["view"], "shadows");
    let shadows = [
        "slider.color_grading.shadow_hue",
        "slider.color_grading.shadow_saturation",
        "slider.color_grading.shadow_luminance",
        "slider.color_grading.blending",
        "slider.color_grading.balance",
    ];
    scroll_panel_to(&mut ui, "slider.color_grading.balance");
    assert_eq!(grading_rows(&ui), shadows);
    assert_eq!(
        row(&ui, "color_grading.shadow_hue"),
        ("Hue".into(), false, true)
    );
    assert_eq!(
        row(&ui, "color_grading.shadow_saturation"),
        ("Saturation".into(), false, false)
    );
    assert_eq!(
        row(&ui, "color_grading.global_hue"),
        ("Hue".into(), true, true)
    );
    assert_eq!(
        row(&ui, "color_grading.blending"),
        ("Blending".into(), false, false)
    );
    let hue = widgets::find(&ui.app, "slider.color_grading.shadow_hue")
        .expect("hue")
        .to_json();
    assert_eq!(
        (&hue["label"], &hue["minimum"], &hue["maximum"]),
        (&"Shadows Hue".into(), &0.0.into(), &360.0.into()),
        "{hue}"
    );
    ui.snapshot("grading-shadows");

    // The range bar and its rows show together, in either text size
    // (#264), in a window smaller than a 13" MacBook's.
    for larger in [true, false] {
        crate::appearance::apply_text_size(&ui.app, larger);
        ui.render();
        scroll_panel_to(&mut ui, "slider.color_grading.balance");
        // Only widgets the panel does not clip are found.
        assert!(
            widgets::find(&ui.app, "develop.color_grading.range.shadows").is_ok(),
            "the range bar shows above Balance (larger text: {larger})"
        );
        let right = |id: &str| {
            let (left, _, width, _) = widgets::find(&ui.app, id).expect(id).rect();
            left + width
        };
        // The heading row ends with the section's switch (#383).
        assert!(
            right("develop.color_grading.range.global") <= right("develop.switch.color_grading"),
            "the range bar fits the panel (larger text: {larger})"
        );
        ui.snapshot(&format!("grading-larger-{larger}"));
    }

    // A range button shows its range.
    scroll_panel_to(&mut ui, "develop.color_grading.range.global");
    click_widget(&mut ui, "develop.color_grading.range.global");
    assert_eq!(inspect(&ui)["view"], "global");
    let button = widgets::find(&ui.app, "develop.color_grading.range.global")
        .expect("button")
        .to_json();
    assert_eq!(button["checked"], true, "{button}");
    scroll_panel_to(&mut ui, "slider.color_grading.balance");
    assert_eq!(
        grading_rows(&ui),
        [
            "slider.color_grading.global_hue",
            "slider.color_grading.global_saturation",
            "slider.color_grading.global_luminance",
            "slider.color_grading.blending",
            "slider.color_grading.balance",
        ]
    );
    assert!(run("develop.color_grading.view", json!({ "view": "teal" })).is_err());

    // Changed ranges are marked and, collapsed, named. A hue alone tints
    // nothing.
    let steps = ui.steps().0;
    run(
        "develop.set",
        json!({
            "color_grading.shadow_hue": 210.0,
            "color_grading.shadow_saturation": 25.0,
            "color_grading.highlight_hue": 45.0,
            "color_grading.midtone_hue": 120.0,
        }),
    )
    .expect("set");
    run("develop.color_grading.view", json!({ "view": "shadows" })).expect("shadows");
    ui.render();
    assert_eq!(ui.steps().0, steps + 1);
    assert_eq!(inspect(&ui)["changed"], "Shadows");
    let marked = widgets::find(&ui.app, "develop.color_grading.range.shadows")
        .expect("button")
        .to_json();
    assert!(
        marked["description"]
            .as_str()
            .is_some_and(|text| text.ends_with("(changed)")),
        "{marked}"
    );
    ui.snapshot("grading-tinted");
    run(
        "develop.section",
        json!({ "section": "color_grading", "expanded": false }),
    )
    .expect("collapse");
    ui.render();
    let summary = scroll_panel_to(&mut ui, "develop.color_grading.summary").to_json();
    assert_eq!(summary["label"], "Shadows", "{summary}");
    ui.snapshot("grading-collapsed");

    let _ = std::fs::remove_dir_all(&workspace);
}
