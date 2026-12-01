//! Sliders B and Sections B (#264) on the real window: the tracks that
//! carry a meaning, the neutral fill from the default, the knob that grows
//! under the pointer, and the sections that grow open and shrink shut.

use std::rc::Rc;

use serde_json::json;
use slint::platform::WindowEvent;
use slint::{ComponentHandle, LogicalPosition, Model};

use super::{Harness, TRACK_HEIGHT};
use crate::control::widgets;
use crate::{Appearance, Palette, layout};

fn workspace(name: &str) -> (std::path::PathBuf, Harness) {
    let workspace = std::env::temp_dir().join(format!("pwl264-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    (workspace, ui)
}

/// How many pixels of `colour` run along the physical row `y` between `from`
/// and `to`.
fn run_of(ui: &Harness, y: u32, from: u32, to: u32, colour: slint::Color) -> usize {
    let colour = (colour.red(), colour.green(), colour.blue());
    (from..to).filter(|x| ui.pixel(*x, y) == colour).count()
}

#[test]
fn sliders_colour_their_meaning_fill_from_the_default_and_grow_under_the_pointer() {
    let (workspace, mut ui) = workspace("sliders");
    ui.render();

    // A track is coloured only where the colour is its meaning.
    let track = |ui: &Harness, id: &str| {
        ui.app
            .get_controls()
            .iter()
            .find(|row| row.id == id)
            .unwrap_or_else(|| panic!("no {id}"))
            .track
            .to_string()
    };
    for (id, expected) in [
        ("white_balance.temperature", "temp"),
        ("white_balance.tint", "tint"),
        ("calibration.shadows_tint", "tint"),
        ("color_mixer.red_hue", "hue-red"),
        ("color_mixer.aqua_hue", "hue-aqua"),
        ("calibration.blue_hue", "hue-blue"),
        ("color_grading.shadow_hue", "hue"),
        ("color_grading.global_hue", "hue"),
        ("light.exposure", ""),
        ("color_mixer.red_saturation", ""),
        ("color_grading.shadow_saturation", ""),
    ] {
        assert_eq!(track(&ui, id), expected, "{id}");
    }

    // At its default the plain track shows no fill; moved, the neutral
    // fill runs from the default's tick to the knob, centre-out.
    let (fill, knob, knob_hover) = {
        let palette = ui.app.global::<Palette>();
        (
            palette.get_slider_fill(),
            palette.get_slider_knob(),
            palette.get_slider_knob_hover(),
        )
    };
    let slider = widgets::find(&ui.app, "slider.light.exposure").expect("exposure");
    let (left, _, width, _) = slider.rect();
    let (_, track_y) = ui.slider_row();
    let y = track_y as u32;
    let (from, to) = (left as u32, (left + width) as u32);
    assert_eq!(run_of(&ui, y, from, to, fill), 0, "no fill at the default");
    ui.editor
        .commands
        .execute("develop.set", &json!({ "light.exposure": 2.5 }))
        .expect("set");
    ui.render();
    let centre = (left + width / 2.0) as u32;
    let filled = run_of(&ui, y, centre, to, fill);
    assert!(
        filled as f32 > width / 6.0,
        "the fill runs right of the default: {filled} px"
    );
    assert_eq!(
        run_of(&ui, y, from, centre - 2, fill),
        0,
        "and not left of it"
    );
    ui.editor
        .commands
        .execute("develop.set", &json!({ "light.exposure": 0.0 }))
        .expect("reset");
    ui.render();

    // The knob is small at rest and grows under the pointer, lighter;
    // it is centred on the track either way.
    let knob_y = y + TRACK_HEIGHT / 2;
    let rest = run_of(&ui, knob_y, from, to, knob);
    let at = slider.point(0.5, 0.5);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(at.x, at.y),
    });
    ui.wait(400);
    ui.render();
    let hovered = run_of(&ui, knob_y, from, to, knob_hover);
    assert!(rest > 0, "a knob at rest");
    assert!(
        hovered > rest,
        "the knob grows under the pointer: {rest} px, then {hovered} px"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

/// With motion on (the checks turn it off), a heading's rows grow open and
/// shrink shut over Metrics.motion-expand, moving the next heading
/// smoothly, and leave nothing behind once shut.
#[test]
fn sections_grow_open_and_shrink_shut() {
    let (workspace, mut ui) = workspace("sections");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    ui.app.global::<Appearance>().set_reduce_motion(false);
    ui.render();
    let commands = Rc::clone(&ui.editor.commands);
    let light = |expanded: bool| {
        commands
            .execute(
                "develop.section",
                &json!({ "section": "light", "expanded": expanded }),
            )
            .expect("light");
    };
    let next = |ui: &Harness| {
        widgets::find(&ui.app, "develop.section.color")
            .expect("the next heading")
            .rect()
            .1
    };
    let open = next(&ui);
    assert!(widgets::find(&ui.app, "slider.light.exposure").is_ok());

    light(false);
    ui.render();
    ui.wait(80);
    ui.render();
    let closing = next(&ui);
    assert!(closing < open, "it starts to close: {closing} after {open}");
    assert!(
        widgets::find(&ui.app, "slider.light.exposure").is_ok(),
        "its rows show while they shrink"
    );
    ui.wait(400);
    ui.render();
    let shut = next(&ui);
    assert!(shut < closing, "and ends shut: {shut} after {closing}");
    assert!(
        widgets::find(&ui.app, "slider.light.exposure").is_err(),
        "nothing behind a shut heading"
    );

    light(true);
    ui.render();
    ui.wait(80);
    ui.render();
    let opening = next(&ui);
    assert!(
        shut < opening && opening < open,
        "it grows: {opening} between {shut} and {open}"
    );
    ui.wait(400);
    ui.render();
    assert_eq!(next(&ui), open, "and ends open where it was");

    // With Reduce Motion it jumps.
    ui.app.global::<Appearance>().set_reduce_motion(true);
    light(false);
    ui.render();
    assert_eq!(next(&ui), shut, "at once");
    light(true);
    ui.render();
    assert_eq!(next(&ui), open);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A value change touches its own row alone (#264): the open sections'
/// expand and every other slider's eases stay idle, so a drag step redraws
/// no animation, and a section closing as a value changes keeps its pace.
#[test]
fn a_value_change_restarts_no_section_or_knob_animation() {
    let (workspace, mut ui) = workspace("idle");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    ui.app.global::<Appearance>().set_reduce_motion(false);
    ui.render();
    let settle = |ui: &mut Harness| {
        ui.wait(400);
        ui.render();
        ui.wait(16);
        ui.render();
    };
    settle(&mut ui);
    assert!(
        !ui.app.window().has_active_animations(),
        "the panel starts at rest"
    );

    // A drag's steps, and a reset, on Contrast under Light.
    for value in [10.0, 20.0, 30.0, 0.0] {
        ui.app
            .invoke_control_changed("light.contrast".into(), value);
        ui.render();
        ui.wait(16);
        ui.render();
        assert!(
            !ui.app.window().has_active_animations(),
            "Contrast at {value} starts no animation"
        );
    }
    ui.app.invoke_control_released("light.contrast".into());

    // Colour closing: where the next heading is 80 ms in, alone and with
    // values set halfway.
    let commands = Rc::clone(&ui.editor.commands);
    let colour = |expanded: bool| {
        commands
            .execute(
                "develop.section",
                &json!({ "section": "color", "expanded": expanded }),
            )
            .expect("colour");
    };
    let next = |ui: &Harness| {
        widgets::find(&ui.app, "develop.section.black_white")
            .expect("the heading after Colour")
            .rect()
            .1
    };
    let closing = |ui: &mut Harness, drag: bool| {
        colour(true);
        settle(ui);
        colour(false);
        ui.render();
        ui.wait(40);
        ui.render();
        if drag {
            ui.app.invoke_control_changed("light.contrast".into(), 25.0);
            ui.app
                .invoke_control_changed("color.saturation".into(), 15.0);
            ui.render();
        }
        ui.wait(40);
        ui.render();
        next(ui)
    };
    let alone = closing(&mut ui, false);
    let dragged = closing(&mut ui, true);
    assert!(
        (alone - dragged).abs() < 0.5,
        "a value set while Colour closes leaves its pace: {dragged} vs {alone}"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Reduce Motion is read from the system again before each section toggle
/// (#264), as the zooms read it per gesture.
#[test]
fn a_section_toggle_reads_reduce_motion_again() {
    let (workspace, ui) = workspace("reread");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    let system = crate::motion::reduced();
    crate::motion::pin_appearance(false);
    ui.app.global::<Appearance>().set_reduce_motion(!system);
    ui.editor
        .commands
        .execute("develop.section", &json!({ "section": "light" }))
        .expect("light");
    let now = ui.app.global::<Appearance>().get_reduce_motion();
    crate::motion::pin_appearance(true);
    assert_eq!(now, system, "the toggle took the system's Reduce Motion");
    let _ = std::fs::remove_dir_all(&workspace);
}
