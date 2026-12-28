//! The Colour Mixer and Calibration (#249) on the real window: the Mixer
//! disclosure under Colour, its swatch row and H/S/L views filtering the
//! rows, the target tool's arming and Esc, black & white turning it off,
//! and Calibration's primaries and collapsed summary.

use std::rc::Rc;

use serde_json::{Value, json};
use slint::ComponentHandle;
use slint::platform::Key;

use super::{Harness, click_widget, scroll_panel_to};
use crate::control::widgets;
use crate::layout;

const BANDS: [(&str, &str); 8] = [
    ("red", "Red"),
    ("orange", "Orange"),
    ("yellow", "Yellow"),
    ("green", "Green"),
    ("aqua", "Aqua"),
    ("blue", "Blue"),
    ("purple", "Purple"),
    ("magenta", "Magenta"),
];
const CHANNELS: [(&str, &str); 3] = [
    ("hue", "Hue"),
    ("saturation", "Saturation"),
    ("luminance", "Luminance"),
];

/// The mixer sliders shown, as (id, accessible label: the full name,
/// though the row shows "Hue" in a band and "Red" across the bands).
fn mixer_rows(ui: &Harness) -> Vec<(String, String)> {
    widgets::list(&ui.app)
        .into_iter()
        .filter(|widget| widget.id.starts_with("slider.color_mixer."))
        .map(|widget| {
            let label = widget.to_json()["label"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            (widget.id, label)
        })
        .collect()
}

/// The row's own name for `control` (and whether the view filters it out).
fn row_name(ui: &Harness, control: &str) -> (String, bool) {
    use slint::Model;
    let row = ui
        .app
        .get_controls()
        .iter()
        .find(|row| row.id == control)
        .expect(control);
    (row.short_label.to_string(), row.filtered)
}

#[test]
fn the_colour_mixer_shows_a_band_or_a_channel_and_calibration_names_its_changes() {
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv249-mixer-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let inspect = |ui: &Harness| ui.editor.inspect_mixer();
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    ui.render();

    // Closed by default: the Colour heading costs no extra row.
    assert!(!shown(&ui, "develop.color_mixer.band.red"));
    assert!(mixer_rows(&ui).is_empty());
    let disclosure = scroll_panel_to(&mut ui, "develop.section.color_mixer").to_json();
    assert_eq!(
        (&disclosure["label"], &disclosure["expanded"]),
        (&"Mixer".into(), &false.into()),
        "{disclosure}"
    );
    run(
        "develop.section",
        json!({ "section": "color_mixer", "expanded": true }),
    )
    .expect("open the mixer");
    ui.render();

    // A band at first: Red's Hue, Saturation and Luminance.
    scroll_panel_to(&mut ui, "develop.color_mixer.band.red");
    assert_eq!(inspect(&ui)["view"], "red");
    let red: Vec<_> = CHANNELS
        .iter()
        .map(|(id, label)| {
            (
                format!("slider.color_mixer.red_{id}"),
                format!("Red {label}"),
            )
        })
        .collect();
    assert_eq!(mixer_rows(&ui), red);
    assert_eq!(row_name(&ui, "color_mixer.red_hue"), ("Hue".into(), false));
    assert_eq!(row_name(&ui, "color_mixer.blue_hue"), ("Hue".into(), true));
    ui.snapshot("mixer-red");

    // A swatch shows its band.
    click_widget(&mut ui, "develop.color_mixer.band.blue");
    assert_eq!(inspect(&ui)["view"], "blue");
    let blue = widgets::find(&ui.app, "develop.color_mixer.band.blue")
        .expect("swatch")
        .to_json();
    assert_eq!(blue["checked"], true, "{blue}");
    assert_eq!(
        mixer_rows(&ui)
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        [
            "slider.color_mixer.blue_hue",
            "slider.color_mixer.blue_saturation",
            "slider.color_mixer.blue_luminance"
        ]
    );

    // L shows every band's Luminance, named for its band.
    click_widget(&mut ui, "develop.color_mixer.channel.luminance");
    assert_eq!(inspect(&ui)["view"], "luminance");
    let luminance: Vec<_> = BANDS
        .iter()
        .map(|(id, label)| {
            (
                format!("slider.color_mixer.{id}_luminance"),
                format!("{label} Luminance"),
            )
        })
        .collect();
    assert_eq!(mixer_rows(&ui), luminance);
    assert_eq!(
        row_name(&ui, "color_mixer.aqua_luminance"),
        ("Aqua".into(), false)
    );
    ui.snapshot("mixer-luminance");

    // The target tool works on the channel shown; Esc ends it, and so does
    // choosing a band. Armed with a channel, it shows that channel.
    click_widget(&mut ui, "develop.color_mixer.target");
    assert_eq!(inspect(&ui)["target"]["armed"], true);
    assert_eq!(inspect(&ui)["target"]["channel"], "luminance");
    let target = widgets::find(&ui.app, "develop.color_mixer.target")
        .expect("target")
        .to_json();
    assert_eq!(target["checked"], true, "{target}");
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(inspect(&ui)["target"]["armed"], false);
    run(
        "develop.color_mixer.target",
        json!({ "on": true, "channel": "hue" }),
    )
    .expect("arm");
    ui.render();
    assert_eq!(inspect(&ui)["view"], "hue");
    assert_eq!(inspect(&ui)["target"]["armed"], true);
    run("develop.color_mixer.view", json!({ "view": "green" })).expect("green");
    ui.render();
    assert_eq!(inspect(&ui)["target"]["armed"], false);
    assert_eq!(inspect(&ui)["view"], "green");
    assert!(run("develop.color_mixer.view", json!({ "view": "teal" })).is_err());
    // Without a rendered photo there is no colour to read; nothing changes.
    let steps = ui.steps().0;
    assert!(
        run(
            "develop.color_mixer.target",
            json!({ "x": 0.5, "y": 0.5, "amount": 20 }),
        )
        .is_err()
    );
    assert_eq!(ui.steps().0, steps);

    // A changed band is marked on its swatch and named.
    run(
        "develop.set",
        json!({ "color_mixer.blue_saturation": -30.0, "color_mixer.orange_luminance": 15.0 }),
    )
    .expect("set");
    ui.render();
    assert_eq!(ui.steps().0, steps + 1);
    assert_eq!(inspect(&ui)["changed"], "Orange, Blue");
    let adjustments = ui
        .editor
        .edits
        .borrow()
        .document()
        .live()
        .adjustments
        .clone();
    assert_eq!(adjustments.color_mixer.blue_saturation, -30.0);
    assert_eq!(
        crate::colour_mixer::edited_bands(&adjustments),
        [false, true, false, false, false, true, false, false]
    );

    // Black & white has no colours to mix: the row says so, the sliders
    // and the target tool are off.
    run("develop.black_white", json!({ "enabled": true })).expect("b&w");
    ui.render();
    assert_eq!(inspect(&ui)["available"], false);
    assert!(shown(&ui, "develop.color_mixer.off"));
    ui.snapshot("mixer-black-white");
    assert!(!shown(&ui, "develop.color_mixer.band.red"));
    let row = scroll_panel_to(&mut ui, "slider.color_mixer.green_hue").to_json();
    assert_eq!(row["enabled"], false, "{row}");
    assert!(run("develop.color_mixer.target", json!({ "on": true })).is_err());
    run("develop.black_white", json!({ "enabled": false })).expect("colour");
    ui.render();
    assert!(shown(&ui, "develop.color_mixer.band.red"));

    // Calibration: its own heading, collapsed at first, with a sub-heading
    // per primary; collapsed, it names what is changed.
    let heading = scroll_panel_to(&mut ui, "develop.section.calibration").to_json();
    assert_eq!(heading["expanded"], false, "{heading}");
    assert!(!shown(&ui, "slider.calibration.red_hue"));
    run(
        "develop.section",
        json!({ "section": "calibration", "expanded": true }),
    )
    .expect("open calibration");
    ui.render();
    for (id, label) in [
        ("calibration.shadows_tint", "Shadows Tint"),
        ("calibration.red_hue", "Red Primary Hue"),
        ("calibration.green_saturation", "Green Primary Saturation"),
        ("calibration.blue_hue", "Blue Primary Hue"),
    ] {
        let slider = scroll_panel_to(&mut ui, &format!("slider.{id}")).to_json();
        assert_eq!(slider["label"], label, "{slider}");
        let short = row_name(&ui, id).0;
        assert!(label.ends_with(&short), "{label} shows {short}");
        assert_eq!(
            (&slider["minimum"], &slider["maximum"]),
            (&(-100.0).into(), &100.0.into()),
            "{slider}"
        );
    }
    for (id, title) in [
        ("calibration.shadows_tint", "Shadows"),
        ("calibration.red_hue", "Red Primary"),
        ("calibration.green_hue", "Green Primary"),
        ("calibration.blue_hue", "Blue Primary"),
    ] {
        let group = scroll_panel_to(&mut ui, &format!("develop.group.{id}")).to_json();
        assert_eq!(group["label"], title, "{group}");
    }
    ui.snapshot("calibration");
    run(
        "develop.set",
        json!({ "calibration.shadows_tint": -10.0, "calibration.blue_saturation": 40.0 }),
    )
    .expect("calibrate");
    run(
        "develop.section",
        json!({ "section": "calibration", "expanded": false }),
    )
    .expect("collapse");
    ui.render();
    let summary = scroll_panel_to(&mut ui, "develop.calibration.summary").to_json();
    assert_eq!(summary["label"], "Shadows, Blue", "{summary}");
    ui.snapshot("calibration-collapsed");
    assert_eq!(inspect(&ui)["calibration_changed"], "Shadows, Blue");

    let _ = std::fs::remove_dir_all(&workspace);
}

/// A target drag ended any way but by letting go (Esc, a band's swatch,
/// black & white, another photo) leaves no preview: its values neither
/// stay on the photo nor ride along with the next step.
#[test]
fn a_target_drag_ended_early_leaves_nothing_behind() {
    use crate::colour_mixer::{Channel, MixerView, TargetDrag};

    let workspace =
        std::env::temp_dir().join(format!("lysarkiv249-mixer-drag-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    ui.render();

    let blue = |ui: &Harness| {
        let edits = ui.editor.edits.borrow();
        let document = edits.document();
        (
            document.live().adjustments.color_mixer.blue_saturation,
            document.committed().adjustments.color_mixer.blue_saturation,
        )
    };
    // The headless window has no GPU frame to pick from, so the press is
    // stood in for: a drag on a blue, started 100 points down.
    let press = |ui: &Harness| {
        let committed = ui
            .editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .clone();
        let drag = TargetDrag::new(Channel::Saturation, &committed, [0.05, 0.05, 0.8], 100.0)
            .expect("blue is in a band");
        ui.editor.set_mixer_target(true);
        ui.editor.mixer.borrow_mut().drag = Some(drag);
        ui.editor.mixer_pointer_move((0.0, 40.0));
        assert_eq!(blue(ui), (30.0, 0.0), "the drag previews");
        assert_eq!(ui.editor.inspect_mixer()["target"]["dragging"], true);
    };
    let left_nothing = |ui: &mut Harness, how: &str, steps: usize| {
        assert_eq!(blue(ui), (0.0, 0.0), "{how}: the preview is gone");
        assert_eq!(
            ui.editor.inspect_mixer()["target"]["dragging"],
            false,
            "{how}"
        );
        // Letting go afterwards is no step, and the next step is clean.
        ui.editor.mixer_pointer_up((0.0, 0.0));
        assert_eq!(ui.steps().0, steps, "{how}: no step");
        let exposure = 0.25 * (steps + 1) as f64;
        run("develop.set", json!({ "light.exposure": exposure })).expect("exposure");
        ui.render();
        assert_eq!(
            blue(ui),
            (0.0, 0.0),
            "{how}: the next step has no stray values"
        );
        assert_eq!(ui.steps().0, steps + 1, "{how}");
    };

    // Esc.
    let steps = ui.steps().0;
    press(&ui);
    ui.press_key(Key::Escape);
    left_nothing(&mut ui, "Esc", steps);

    // Choosing a band's swatch.
    let steps = ui.steps().0;
    press(&ui);
    ui.editor.set_mixer_view(MixerView::Band(5));
    left_nothing(&mut ui, "a swatch", steps);

    // Black & white turned on mid-drag: the next move ends the drag.
    press(&ui);
    run("develop.black_white", json!({ "enabled": true })).expect("b&w");
    ui.render();
    let steps = ui.steps().0;
    ui.editor.mixer_pointer_move((0.0, 0.0));
    left_nothing(&mut ui, "black & white", steps);
    run("develop.black_white", json!({ "enabled": false })).expect("colour");
    ui.render();

    // The Tone Curve's target tool (#248) and this one take turns: arming
    // either ends the other.
    let curve = ui.app.global::<crate::ToneCurveState>();
    run("develop.tone_curve.target", json!({ "armed": true })).expect("curve");
    assert!(curve.get_targeting());
    run("develop.color_mixer.target", json!({ "on": true })).expect("mixer");
    assert!(ui.editor.mixer_targeting());
    assert!(!curve.get_targeting(), "the mixer's tool ends the curve's");
    run("develop.tone_curve.target", json!({ "armed": true })).expect("curve");
    assert!(curve.get_targeting());
    assert!(
        !ui.editor.mixer_targeting(),
        "the curve's tool ends the mixer's"
    );
    run("develop.tone_curve.target_cancel", json!({})).expect("cancel");

    // A drag still under way when another photo opens stays with neither.
    press(&ui);
    let other = workspace.join("other.pef");
    std::fs::write(&other, b"raw").expect("other");
    ui.editor
        .open_photo(&other, crate::develop::Surroundings::default());
    ui.render();
    assert_eq!(ui.editor.inspect_mixer()["target"]["dragging"], false);
    let steps = ui.steps().0;
    ui.editor.mixer_pointer_up((0.0, 0.0));
    assert_eq!(ui.steps().0, steps, "no step on the new photo");
    assert_eq!(blue(&ui), (0.0, 0.0));

    let _ = std::fs::remove_dir_all(&workspace);
}
