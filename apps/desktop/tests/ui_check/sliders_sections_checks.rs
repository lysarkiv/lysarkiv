//! Sliders B and Sections B (#264) on the real window: the tracks that
//! carry a meaning, the neutral fill from the default, the knob that grows
//! under the pointer, the sections that grow open and shrink shut, and
//! headings that read as buttons (#378).

use std::{ops::ControlFlow, rc::Rc};

use i_slint_core::{item_tree::ItemRc, items::ComplexText, window::WindowInner};
use serde_json::json;
use slint::platform::WindowEvent;
use slint::{ComponentHandle, LogicalPosition, Model};

use super::{Harness, TRACK_HEIGHT};
use crate::appearance::{self, Accent, Theme};
use crate::control::widgets;
use crate::{Appearance, DevelopMetrics, Palette, layout};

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
fn develop_value_contrast_follows_edits_and_reset_in_both_themes() {
    let (workspace, ui) = workspace("value-contrast");
    let ink = |expected: &str| {
        let window = WindowInner::from_pub(ui.app.window());
        let root = ItemRc::new_root(window.component());
        root.visit_descendants(|item| {
            if item.is_visible()
                && let Some(text) = item.downcast::<ComplexText>()
            {
                let text = text.as_pin_ref();
                if ComplexText::FIELD_OFFSETS.text().apply_pin(text).get() == expected {
                    return ControlFlow::Break((
                        ComplexText::FIELD_OFFSETS
                            .color()
                            .apply_pin(text)
                            .get()
                            .color(),
                        ComplexText::FIELD_OFFSETS
                            .font_weight()
                            .apply_pin(text)
                            .get(),
                    ));
                }
            }
            ControlFlow::Continue(())
        })
        .unwrap_or_else(|| panic!("no visible value {expected}"))
    };
    let set_exposure = |ev| {
        ui.editor
            .commands
            .execute("develop.set", &json!({ "light.exposure": ev }))
            .expect("set exposure");
    };
    let rgb = |color: slint::Color| [color.red(), color.green(), color.blue()];
    let custom = Accent::parse("#ffc0a0").expect("custom accent");
    for theme in [Theme::Graphite, Theme::Warm] {
        appearance::apply(&ui.app, theme);
        custom.show(&ui.app.global::<Appearance>());
        let palette = ui.app.global::<Palette>();
        let (default, weight) = ink("0.00 EV");
        assert_eq!(weight, 400, "{theme:?}");
        for surface in [palette.get_panel(), palette.get_raised()] {
            assert!(appearance::contrast(rgb(default), rgb(surface)) >= 4.5);
        }
        assert!(
            appearance::contrast(rgb(default), rgb(palette.get_panel()))
                < appearance::contrast(rgb(palette.get_muted()), rgb(palette.get_panel()))
        );

        set_exposure(1.25);
        assert_eq!(ink("+1.25 EV"), (palette.get_text(), 600), "{theme:?}");
        set_exposure(0.);
        assert_eq!(ink("0.00 EV"), (default, 400), "{theme:?}");
    }
    drop(ui);
    std::fs::remove_dir_all(&workspace).expect("clean up workspace");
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
    // The headings collapsed by default (LUTs among them) shut at once.
    ui.render();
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

fn rgb(colour: slint::Color) -> (u8, u8, u8) {
    (colour.red(), colour.green(), colour.blue())
}

fn distance(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
    let d = |x: u8, y: u8| u32::from(x.abs_diff(y));
    d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)
}

/// Section headings read as buttons (#378): open, a heading's text is
/// Palette.heading-open, collapsed the darker heading-closed, far apart in
/// both themes and with a custom accent; the pointer lays a soft band
/// across its row, a little past its start, and keeps it over a button or
/// pill on the row; and a click anywhere on it, its marker or its far end,
/// still folds and opens it.
#[test]
fn section_headings_tell_open_from_collapsed_and_fold_from_anywhere() {
    const SCALE: f32 = 2.0;
    const HEADING: &str = "develop.section.light";
    let (workspace, mut ui) = workspace("headings");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    ui.set_scale(SCALE);
    let commands = Rc::clone(&ui.editor.commands);
    let light = |expanded: bool| {
        commands
            .execute(
                "develop.section",
                &json!({ "section": "light", "expanded": expanded }),
            )
            .expect("light");
    };
    // Past the hover and marker eases.
    let settle = |ui: &mut Harness| {
        ui.wait(300);
        ui.render();
    };
    let rect = |ui: &Harness| widgets::find(&ui.app, HEADING).expect("Light").rect();
    let expanded = |ui: &Harness| {
        widgets::find(&ui.app, HEADING).expect("Light").to_json()["expanded"] == true
    };
    let physical = |logical: f32| (logical * SCALE) as u32;
    // How close the heading's pixels come to `ink`.
    let nearest = |ui: &Harness, ink: slint::Color| {
        let (left, top, width, height) = rect(ui);
        let mut best = u32::MAX;
        for y in physical(top)..physical(top + height) {
            for x in physical(left)..physical(left + width) {
                best = best.min(distance(ui.pixel(x, y), rgb(ink)));
            }
        }
        best
    };

    let custom = Accent::parse(&appearance::hex([0xff, 0xc8, 0x6e])).expect("custom accent");
    for (theme, accent) in [
        (Theme::Graphite, Accent::Theme),
        (Theme::Warm, Accent::Theme),
        (Theme::Graphite, custom),
        (Theme::Warm, custom),
    ] {
        let stage = format!("{theme:?} {accent:?}");
        appearance::apply(&ui.app, theme);
        accent.show(&ui.app.global::<Appearance>());
        let palette = ui.app.global::<Palette>();
        let (open, closed) = (palette.get_heading_open(), palette.get_heading_closed());
        assert!(
            distance(rgb(open), rgb(closed)) >= 150,
            "{stage}: open {open:?} and collapsed {closed:?} read apart"
        );
        light(true);
        settle(&mut ui);
        let lit = nearest(&ui, open);
        assert!(
            lit < 40,
            "{stage}: open, Light is heading-open, off by {lit}"
        );
        light(false);
        settle(&mut ui);
        let bright = nearest(&ui, open);
        let dim = nearest(&ui, closed);
        assert!(
            bright > 90 && dim < 40,
            "{stage}: collapsed, Light is heading-closed (off by {dim}), nothing heading-open \
             (nearest {bright})"
        );
    }
    appearance::apply(&ui.app, Theme::Graphite);
    Accent::Theme.show(&ui.app.global::<Appearance>());

    // The band: under the pointer the row's end, and a point just before
    // the heading's start, lighten.
    let (left, top, width, height) = rect(&ui);
    let inset = ui.app.global::<DevelopMetrics>().get_heading_band_inset();
    let y = physical(top + height / 2.0);
    let probes = [physical(left + width - 1.0), physical(left - inset / 2.0)];
    let resting = probes.map(|x| ui.pixel(x, y));
    let at = widgets::find(&ui.app, HEADING)
        .expect("Light")
        .point(0.9, 0.5);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(at.x, at.y),
    });
    settle(&mut ui);
    for (x, rest) in probes.into_iter().zip(resting) {
        let lit = ui.pixel(x, y);
        let sum = |c: (u8, u8, u8)| u32::from(c.0) + u32::from(c.1) + u32::from(c.2);
        assert!(
            sum(lit) >= sum(rest) + 20,
            "the band lightens the row at {x}: {rest:?}, then {lit:?}"
        );
    }

    // A click on the heading's far end opens it, one on its marker folds
    // it again.
    assert!(!expanded(&ui));
    let far = widgets::find(&ui.app, HEADING)
        .expect("Light")
        .point(0.98, 0.5);
    ui.click(far.x, far.y);
    ui.render();
    assert!(expanded(&ui), "a click on the heading's far end opens it");
    let marker = ui.app.global::<DevelopMetrics>().get_fold_marker_size();
    let (left, top, _, height) = rect(&ui);
    ui.click(left + marker / 2.0, top + height / 2.0);
    ui.render();
    assert!(!expanded(&ui), "and one on its marker folds it");

    // A button or pill on a heading's row takes the pointer from the row,
    // and reports it: over Presets' ＋ and ⋯ and Colour's Mixer the band
    // stays.
    commands
        .execute(
            "develop.section",
            &json!({ "section": "color", "expanded": true }),
        )
        .expect("colour");
    // Disabled, ＋ and ⋯ let the pointer through, so they would not show
    // the band's loss. With the presets commands installed, a presets
    // folder and a photo whose controls are live (`develop.preset.new`
    // runs), they take it.
    let library = super::test_library(
        &ui,
        crate::library::LibraryPaths {
            catalog: workspace.join("catalog.sqlite3"),
            cache_dir: workspace.join("cache"),
        },
    );
    crate::presets::install(&ui.app, &library, &ui.editor);
    ui.app.set_controls_enabled(true);
    ui.app.global::<crate::PresetState>().set_available(true);
    ui.render();
    let mixer = widgets::find(&ui.app, "develop.section.color_mixer").expect("Mixer");
    assert_eq!(mixer.to_json()["label"], "Mixer", "{}", mixer.to_json());
    for (heading, child) in [
        ("develop.section.presets", "preset.new"),
        ("develop.section.presets", "preset.actions"),
        ("develop.section.color", "develop.section.color_mixer"),
    ] {
        let enabled = widgets::find(&ui.app, child).expect(child).to_json()["enabled"].clone();
        assert_ne!(enabled, false, "{child} takes the pointer");
        let (left, top, _, height) = widgets::find(&ui.app, heading).expect(heading).rect();
        // Left of the heading: only the band reaches there.
        let probe = (physical(left - inset / 2.0), physical(top + height / 2.0));
        let away = widgets::find(&ui.app, "develop.section.light")
            .expect("Light")
            .point(0.5, 3.0);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(away.x, away.y),
        });
        settle(&mut ui);
        let rest = ui.pixel(probe.0, probe.1);
        let at = widgets::find(&ui.app, child).expect(child).point(0.5, 0.5);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(at.x, at.y),
        });
        settle(&mut ui);
        let lit = ui.pixel(probe.0, probe.1);
        let sum = |c: (u8, u8, u8)| u32::from(c.0) + u32::from(c.1) + u32::from(c.2);
        assert!(
            sum(lit) >= sum(rest) + 20,
            "over {child}, {heading}'s band stays: {rest:?}, then {lit:?}"
        );
    }

    // A child that goes while hovered leaves no band behind: Colour folded
    // by command under the pointer on its Mixer and opened again. The new
    // Mixer has not seen the pointer yet, so the band waits for it to move.
    let colour = |expanded: bool| {
        commands
            .execute(
                "develop.section",
                &json!({ "section": "color", "expanded": expanded }),
            )
            .expect("colour");
    };
    let (left, top, _, height) = widgets::find(&ui.app, "develop.section.color")
        .expect("Colour")
        .rect();
    let probe = (physical(left - inset / 2.0), physical(top + height / 2.0));
    let mixer = |ui: &Harness| {
        widgets::find(&ui.app, "develop.section.color_mixer")
            .expect("Mixer")
            .point(0.5, 0.5)
    };
    let at = mixer(&ui);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(at.x, at.y),
    });
    settle(&mut ui);
    let lit = ui.pixel(probe.0, probe.1);
    colour(false);
    settle(&mut ui);
    let rest = ui.pixel(probe.0, probe.1);
    assert_ne!(lit, rest, "folding Colour takes its Mixer and its band");
    colour(true);
    settle(&mut ui);
    assert_eq!(
        ui.pixel(probe.0, probe.1),
        rest,
        "Colour's band stays dark once its Mixer is made again"
    );
    let at = mixer(&ui);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(at.x, at.y + 1.0),
    });
    settle(&mut ui);
    assert_eq!(
        ui.pixel(probe.0, probe.1),
        lit,
        "and lights again under the pointer"
    );
    snapshot_headings(&mut ui);
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The headings for the PR's screenshots (PHOTO_WORKFLOW_UI_SNAPSHOT):
/// White Balance and Light folded so more headings show, Colour (with its
/// Mixer) and Presence (with its Detail) open, the pointer on Colour's
/// row, in both themes.
fn snapshot_headings(ui: &mut Harness) {
    let commands = Rc::clone(&ui.editor.commands);
    for (section, expanded) in [
        ("white_balance", false),
        ("light", false),
        ("color", true),
        ("presence", true),
    ] {
        commands
            .execute(
                "develop.section",
                &json!({ "section": section, "expanded": expanded }),
            )
            .expect(section);
    }
    ui.render();
    let at = widgets::find(&ui.app, "develop.section.color")
        .expect("Colour")
        .point(0.6, 0.5);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(at.x, at.y),
    });
    for theme in [Theme::Graphite, Theme::Warm] {
        appearance::apply(&ui.app, theme);
        ui.snapshot(&format!("headings-{}", theme.name()));
    }
    appearance::apply(&ui.app, Theme::Graphite);
}
