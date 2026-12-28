//! The Tone Curve (#248) on the real window: the editor behind its
//! collapsed heading, its channels, point and region drags, split handles
//! and double-click resets as one step each, its commands, and the target
//! adjustment tool on a developed photo.

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use develop::{InputHost, install_input};
use develop_settings::{CurveChannel, ToneCurveAdjustments};
use serde_json::{Value, json};
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model};

use super::{Harness, click_widget, headless_compositor, scroll_panel_to, widget_checked};
use crate::control::widgets;
use crate::{LibraryState, ToneCurveState, develop, layout};

const PLOT: &str = "develop.tone_curve.plot";
const SPLITS: &str = "develop.tone_curve.splits";
const TARGET: &str = "develop.tone_curve.target";

/// Where curve point `x`, `y` (0 to 255, from the bottom left) is on the
/// plot, as the editor maps it (DevelopMetrics.curve-inset in from each edge).
fn on_plot(ui: &Harness, [x, y]: [f32; 2]) -> LogicalPosition {
    const INSET: f32 = 5.0;
    let (left, top, width, height) = widgets::find(&ui.app, PLOT).expect(PLOT).rect();
    LogicalPosition::new(
        left + INSET + x / 255.0 * (width - 2.0 * INSET),
        top + INSET + (1.0 - y / 255.0) * (height - 2.0 * INSET),
    )
}

/// Presses at `from`, moves to `to` in four steps and lets go.
fn drag(ui: &mut Harness, from: LogicalPosition, to: LogicalPosition) {
    ui.press(from.x, from.y);
    for step in 1..=4 {
        ui.wait(16);
        let t = step as f32 / 4.0;
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(
                from.x + (to.x - from.x) * t,
                from.y + (to.y - from.y) * t,
            ),
        });
        slint::platform::update_timers_and_animations();
    }
    ui.release(to.x, to.y);
    ui.wait(1_000);
    ui.render();
}

fn double_click(ui: &mut Harness, at: LogicalPosition) {
    ui.press(at.x, at.y);
    ui.wait(40);
    ui.release(at.x, at.y);
    ui.wait(80);
    ui.press(at.x, at.y);
    ui.wait(40);
    ui.release(at.x, at.y);
    ui.wait(1_000);
    ui.render();
}

fn curve(ui: &Harness) -> ToneCurveAdjustments {
    ui.editor.edits.borrow().tone_curve().clone()
}

fn shown(ui: &mut Harness, id: &str) -> bool {
    ui.render();
    widgets::find(&ui.app, id).is_ok()
}

#[test]
fn tone_curve_editor_drags_points_regions_and_splits_one_step_each() {
    let workspace = std::env::temp_dir().join(format!(
        "lysarkiv248-tone-curve-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let state = app.global::<ToneCurveState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |command: &str, params: Value| {
        commands.execute(command, &params).expect(command);
    };
    let undo_label = |ui: &Harness| ui.app.get_undo_label().to_string();

    // Collapsed at first: the heading only, last in the panel.
    scroll_panel_to(&mut ui, "develop.section.tone_curve");
    assert!(!shown(&mut ui, PLOT));
    assert!(
        !shown(&mut ui, "develop.tone_curve.summary"),
        "nothing edited"
    );
    run("develop.section", json!({ "section": "tone_curve" }));
    scroll_panel_to(&mut ui, SPLITS);
    for id in [
        PLOT,
        SPLITS,
        TARGET,
        "develop.tone_curve.parametric",
        "develop.tone_curve.rgb",
        "develop.tone_curve.red",
        "develop.tone_curve.green",
        "develop.tone_curve.blue",
        "slider.tone_curve.highlights",
        "slider.tone_curve.shadows",
    ] {
        assert!(shown(&mut ui, id), "{id}");
    }
    assert!(widget_checked(&ui, "develop.tone_curve.parametric"));
    assert_eq!(state.get_channel(), 0);
    let start = ui.steps();

    // Parametric: a drag up over the darks raises Darks, one step named
    // for it.
    let from = on_plot(&ui, [100.0, 100.0]);
    let to = LogicalPosition::new(from.x, from.y - 30.0);
    drag(&mut ui, from, to);
    let darks = curve(&ui).darks;
    assert!(darks > 10.0, "darks {darks}");
    assert_eq!(
        (curve(&ui).lights, curve(&ui).shadows, curve(&ui).highlights),
        (0.0, 0.0, 0.0)
    );
    assert_eq!(ui.steps(), (start.0 + 1, start.0 + 1));
    assert_eq!(undo_label(&ui), "Undo Curve Darks");
    assert!(widget_checked(&ui, "develop.tone_curve.parametric"));

    // A split handle's drag is one step; a double-click puts it back.
    let strip = widgets::find(&ui.app, SPLITS).expect(SPLITS);
    let (left, _, width, _) = strip.rect();
    let at = |percent: f32| left + 5.0 + percent / 100.0 * (width - 10.0);
    let y = strip.point(0.5, 0.5).y;
    drag(
        &mut ui,
        LogicalPosition::new(at(25.0), y),
        LogicalPosition::new(at(35.0), y),
    );
    let moved = curve(&ui).splits();
    assert!((moved[0] - 35.0).abs() < 1.5, "{moved:?}");
    assert_eq!(&moved[1..], &[50.0, 75.0]);
    assert_eq!(ui.steps().0, start.0 + 2);
    assert_eq!(undo_label(&ui), "Undo Tone Curve Splits");
    double_click(&mut ui, LogicalPosition::new(at(moved[0]), y));
    assert_eq!(curve(&ui).splits(), [25.0, 50.0, 75.0]);
    assert_eq!(ui.steps().0, start.0 + 3);

    // The RGB point curve: the amounts and splits hide.
    click_widget(&mut ui, "develop.tone_curve.rgb");
    assert_eq!(state.get_channel(), 1);
    assert!(widget_checked(&ui, "develop.tone_curve.rgb"));
    assert!(!shown(&mut ui, SPLITS));
    assert!(!shown(&mut ui, "slider.tone_curve.highlights"));
    assert_eq!(state.get_points().row_count(), 2, "the two ends");
    assert_eq!(ui.steps().0, start.0 + 3, "showing a channel is no step");

    // A drag from the line adds a point there and moves it: one step.
    let from = on_plot(&ui, [128.0, 128.0]);
    let to = on_plot(&ui, [128.0, 160.0]);
    drag(&mut ui, from, to);
    let points = curve(&ui).points(CurveChannel::Rgb).to_vec();
    assert_eq!(points.len(), 3, "{points:?}");
    let [x, y] = points[1];
    assert!(
        (x - 128.0).abs() <= 2.0 && (y - 160.0).abs() <= 3.0,
        "{points:?}"
    );
    assert_eq!(ui.steps().0, start.0 + 4);
    assert_eq!(undo_label(&ui), "Undo Tone Curve RGB");
    assert_eq!(state.get_points().row_count(), 3);
    assert_eq!(state.get_edited().row_data(1), Some(true));
    assert_eq!(state.get_active(), -1, "no point taken after the drag");

    // Dragging that point moves it, keeping its order.
    let (from, to) = (on_plot(&ui, points[1]), on_plot(&ui, [100.0, 140.0]));
    drag(&mut ui, from, to);
    let moved = curve(&ui).points(CurveChannel::Rgb).to_vec();
    assert_eq!(moved.len(), 3);
    assert!((moved[1][0] - 100.0).abs() <= 2.0, "{moved:?}");
    assert_eq!(ui.steps().0, start.0 + 5);

    // A second point, on Red this time, by command; the heading names
    // what is edited.
    run(
        "develop.tone_curve.points",
        json!({ "channel": "red", "points": "0:0,64:50,255:255" }),
    );
    assert_eq!(undo_label(&ui), "Undo Tone Curve Red");
    assert_eq!(
        curve(&ui).points(CurveChannel::Red),
        &[[0.0, 0.0], [64.0, 50.0], [255.0, 255.0]]
    );
    assert_eq!(state.get_channel(), 1, "a command leaves the shown channel");
    assert_eq!(
        state.get_summary().as_str(),
        "Parametric, RGB, Red",
        "{}",
        state.get_summary()
    );

    // Double-clicking a point takes it off; elsewhere it resets the curve.
    let at = on_plot(&ui, moved[1]);
    double_click(&mut ui, at);
    assert_eq!(
        curve(&ui).points(CurveChannel::Rgb).len(),
        0,
        "back to the line"
    );
    assert_eq!(ui.steps().0, start.0 + 7);
    run(
        "develop.tone_curve.points",
        json!({ "channel": "rgb", "points": "0:20,128:140,255:235" }),
    );
    assert_eq!(ui.steps().0, start.0 + 8);
    // A double-click on the line, away from the points, resets the
    // channel too: its first press adds no point (one step, not three).
    let line = curve(&ui).curves().point.evaluate(64.0 / 255.0) * 255.0;
    let at = on_plot(&ui, [64.0, line]);
    double_click(&mut ui, at);
    assert!(curve(&ui).is_channel_identity(CurveChannel::Rgb));
    assert_eq!(undo_label(&ui), "Undo Reset Tone Curve RGB");
    assert_eq!(ui.steps().0, start.0 + 9);
    ui.editor.undo();
    ui.render();
    let at = on_plot(&ui, [40.0, 220.0]);
    double_click(&mut ui, at);
    assert!(curve(&ui).is_channel_identity(CurveChannel::Rgb));
    assert_eq!(ui.steps().0, start.0 + 9);
    ui.editor.undo();
    ui.render();
    assert_eq!(
        curve(&ui).points(CurveChannel::Rgb),
        &[[0.0, 20.0], [128.0, 140.0], [255.0, 235.0]]
    );

    // The commands: channel, splits, reset; and the inspected state.
    run("develop.tone_curve.channel", json!({ "channel": "blue" }));
    assert_eq!(state.get_channel(), 4);
    assert!(widget_checked(&ui, "develop.tone_curve.blue"));
    run(
        "develop.tone_curve.splits",
        json!({ "shadows": 20.0, "highlights": 80.0 }),
    );
    assert_eq!(curve(&ui).splits(), [20.0, 50.0, 80.0]);
    let inspected = crate::tone_curve::inspect(&ui.app, &ui.editor.edits.borrow());
    assert_eq!(inspected["channel"], "blue");
    assert_eq!(inspected["edited"], json!(["parametric", "rgb", "red"]));
    assert_eq!(inspected["splits"], json!([20.0, 50.0, 80.0]));
    assert_eq!(
        inspected["points"]["red"],
        json!([[0.0, 0.0], [64.0, 50.0], [255.0, 255.0]])
    );
    assert!(
        ui.editor
            .edits
            .borrow()
            .summary()
            .contains("Curve Splits 20/50/80"),
        "{}",
        ui.editor.edits.borrow().summary()
    );
    run(
        "develop.tone_curve.reset",
        json!({ "channel": "parametric" }),
    );
    assert_eq!(curve(&ui).darks, 0.0);
    assert_eq!(curve(&ui).splits(), [25.0, 50.0, 75.0]);
    assert_eq!(undo_label(&ui), "Undo Reset Tone Curve Parametric");
    let before = ui.steps().0;
    run("develop.tone_curve.reset", json!({}));
    assert!(curve(&ui).is_default());
    assert_eq!(ui.steps().0, before + 1);
    assert!(
        commands
            .execute(
                "develop.tone_curve.points",
                &json!({ "channel": "parametric", "points": "0:0,255:255" }),
            )
            .is_err()
    );
    assert!(
        commands
            .execute(
                "develop.tone_curve.points",
                &json!({ "channel": "red", "points": "0:0" }),
            )
            .is_err()
    );
    assert_eq!(ui.steps().0, before + 1, "refused, no step");

    // The target tool arms by its button and command, and Esc ends it.
    click_widget(&mut ui, TARGET);
    assert!(state.get_targeting());
    assert!(widget_checked(&ui, TARGET));
    ui.press_key(Key::Escape);
    ui.render();
    assert!(!state.get_targeting());
    assert!(!widget_checked(&ui, TARGET));
    run("develop.tone_curve.target", json!({ "armed": true }));
    assert!(state.get_targeting());
    run("develop.pick_white_balance", json!({}));
    ui.render();
    assert!(!state.get_targeting(), "the eyedropper ends it");
    run("develop.tone_curve.target", json!({}));
    assert!(state.get_targeting());
    assert!(
        !app.global::<crate::WhiteBalanceState>().get_picking(),
        "and it ends the eyedropper"
    );
    run("develop.tone_curve.target_cancel", json!({}));
    assert!(!state.get_targeting());

    // Collapsed with an edit, the heading names it.
    run(
        "develop.tone_curve.points",
        json!({ "channel": "green", "points": "0:0,128:150,255:255" }),
    );
    run(
        "develop.section",
        json!({ "section": "tone_curve", "expanded": false }),
    );
    scroll_panel_to(&mut ui, "develop.section.tone_curve");
    assert!(!shown(&mut ui, PLOT));
    let summary = widgets::find(&ui.app, "develop.tone_curve.summary").expect("summary");
    assert_eq!(summary.to_json()["label"], "Green", "{}", summary.to_json());

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The target adjustment tool on a developed photo: a vertical drag on
/// the photo moves the shown curve where the tone under the pointer falls,
/// as one step, and hovering marks that tone on the plot.
#[test]
fn the_target_tool_moves_the_curve_where_the_photo_tone_falls() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    // The window and the Develop controller together outgrow a test
    // thread's 2 MB stack in a debug build.
    let check = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(target_tool_check)
        .expect("thread");
    if let Err(panic) = check.join() {
        std::panic::resume_unwind(panic);
    }
}

fn target_tool_check() {
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    let workspace = std::env::temp_dir().join(format!(
        "lysarkiv248-tone-curve-target-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor.develop.start_on(compositor);
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.app.global::<LibraryState>().set_active(false);
    ui.editor
        .open_photo(&source, develop::Surroundings::default());
    let deadline = Instant::now() + Duration::from_secs(300);
    while !(ui.editor.develop.render_report().opened && ui.app.get_controls_enabled()) {
        assert!(Instant::now() < deadline, "the photo did not open");
        assert_eq!(*ui.editor.fatal_error.borrow(), None);
        ui.editor.develop.pump();
        slint::platform::update_timers_and_animations();
        std::thread::sleep(Duration::from_millis(2));
    }
    ui.render();
    let app = ui.app.clone_strong();
    let state = app.global::<ToneCurveState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |command: &str, params: Value| {
        commands.execute(command, &params).expect(command);
    };
    run("develop.section", json!({ "section": "tone_curve" }));
    run("develop.tone_curve.channel", json!({ "channel": "rgb" }));
    let undo = ui.steps().0;

    // Hovering marks the tone; a drag up adds a point there and raises it.
    run("develop.tone_curve.target", json!({ "armed": true }));
    let view = widgets::find(&ui.app, "develop.viewport").expect("viewport");
    let at = view.point(0.5, 0.5);
    ui.dispatch(WindowEvent::PointerMoved { position: at });
    ui.render();
    let marker = state.get_marker();
    assert!((0.0..=255.0).contains(&marker), "marker {marker}");
    drag(&mut ui, at, LogicalPosition::new(at.x, at.y - 40.0));
    let points = curve(&ui).points(CurveChannel::Rgb).to_vec();
    assert_eq!(points.len(), 3, "{points:?}");
    let [x, y] = points[1];
    assert!((x - marker.round()).abs() <= 1.0, "{points:?} at {marker}");
    assert!(y > x, "raised: {points:?}");
    assert_eq!(ui.steps().0, undo + 1, "one step");
    assert_eq!(ui.app.get_undo_label(), "Undo Tone Curve RGB");
    assert!(state.get_targeting(), "still armed");
    scroll_panel_to(&mut ui, PLOT);
    ui.snapshot("tone-curve-rgb");

    // Dragged far down, the point stops at the plot's floor: the target
    // tool never takes its point off.
    drag(&mut ui, at, LogicalPosition::new(at.x, at.y + 380.0));
    let floored = curve(&ui).points(CurveChannel::Rgb).to_vec();
    assert_eq!(floored.len(), 3, "the point stays: {floored:?}");
    assert_eq!(floored[1], [points[1][0], 0.0], "{floored:?}");
    assert_eq!(ui.steps().0, undo + 2);
    ui.editor.undo();
    ui.render();
    assert_eq!(curve(&ui).points(CurveChannel::Rgb), points.as_slice());

    // Under the parametric curve it moves the region of that tone.
    run(
        "develop.tone_curve.channel",
        json!({ "channel": "parametric" }),
    );
    drag(&mut ui, at, LogicalPosition::new(at.x, at.y + 40.0));
    let curve_now = curve(&ui);
    let id = crate::tone_curve::region_at(&curve_now, marker);
    let amount = develop_settings::control(id.as_str())
        .expect("registered")
        .get(&ui.editor.edits.borrow().document().committed().adjustments);
    assert!(amount < 0.0, "{} {amount}", id.as_str());
    assert_eq!(ui.steps().0, undo + 2);
    ui.snapshot("tone-curve-target");

    ui.press_key(Key::Escape);
    assert!(!state.get_targeting());
    ui.editor.develop.shutdown();
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The curve position (curve units, from the bottom left) of a logical
/// position on the plot: the inverse of [`on_plot`].
fn from_plot(ui: &Harness, at: LogicalPosition) -> [f32; 2] {
    const INSET: f32 = 5.0;
    let (left, top, width, height) = widgets::find(&ui.app, PLOT).expect(PLOT).rect();
    [
        (at.x - left - INSET) / (width - 2.0 * INSET) * 255.0,
        (1.0 - (at.y - top - INSET) / (height - 2.0 * INSET)) * 255.0,
    ]
}

/// A logical position as a Retina screen reports it: on a physical pixel.
fn on_pixel(at: LogicalPosition, scale: f32) -> LogicalPosition {
    LogicalPosition::new(
        (at.x * scale).round() / scale,
        (at.y * scale).round() / scale,
    )
}

/// #253: on a Retina screen (scale 2) a drag on the plot follows the
/// pointer. Under the parametric curve the region's amount is solved so
/// the curve at the grabbed input passes through the pointer, with the
/// region shaded, a handle where it was grabbed and a "Lights +23" label;
/// a point curve's point sits under the pointer, with no snapping.
#[test]
fn tone_curve_drags_follow_the_pointer_at_retina_scale() {
    const SCALE: f32 = 2.0;
    // Half of DevelopMetrics.curve-grab: how far (points) a press on the plot
    // moves before a region's drag begins.
    const DEAD_ZONE: f32 = 4.0;
    let workspace = std::env::temp_dir().join(format!(
        "lysarkiv253-tone-curve-retina-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.set_scale(SCALE);
    assert_eq!(ui.app.window().scale_factor(), SCALE);
    let app = ui.app.clone_strong();
    let state = app.global::<ToneCurveState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |command: &str, params: Value| {
        commands.execute(command, &params).expect(command);
    };
    run("develop.section", json!({ "section": "tone_curve" }));
    scroll_panel_to(&mut ui, SPLITS);
    assert!(shown(&mut ui, PLOT));
    let start = ui.steps().0;
    let accent = app.global::<crate::Palette>().get_curve_point_active();
    let accent = (accent.red(), accent.green(), accent.blue());
    let label = |ui: &mut Harness| {
        ui.render();
        widgets::find(&ui.app, "develop.tone_curve.region")
            .ok()
            .and_then(|widget| widget.to_json()["label"].as_str().map(str::to_owned))
    };

    // Hovering shades the region beneath the pointer and names it.
    let hover = on_pixel(on_plot(&ui, [100.0, 30.0]), SCALE);
    ui.dispatch(WindowEvent::PointerMoved { position: hover });
    assert_eq!(label(&mut ui).as_deref(), Some("Darks 0"));
    let shaded = |ui: &Harness, at: [f32; 2]| {
        let at = on_plot(ui, at);
        ui.pixel((at.x * SCALE) as u32, (at.y * SCALE) as u32)
    };
    assert_ne!(
        shaded(&ui, [100.0, 30.0]),
        shaded(&ui, [30.0, 200.0]),
        "the darks are shaded, the shadows not"
    );
    assert_eq!(state.get_region(), -1, "hovering moves nothing");

    // A drag up over the lights, from below the curve: the curve at the
    // grabbed input jumps to the pointer and follows it while Lights has
    // range, then stops at +100.
    let from = on_pixel(on_plot(&ui, [160.0, 140.0]), SCALE);
    let grabbed = from_plot(&ui, from)[0];
    ui.press(from.x, from.y);
    assert_eq!(state.get_region(), 2, "Lights");
    let mut followed = 0;
    for step in 1..=32 {
        ui.wait(8);
        let at = on_pixel(
            LogicalPosition::new(from.x + step as f32 * 0.5, from.y - step as f32 * 1.25),
            SCALE,
        );
        ui.dispatch(WindowEvent::PointerMoved { position: at });
        let pointer = from_plot(&ui, at)[1];
        let curve = curve(&ui);
        let reached = curve.curves().parametric.evaluate(grabbed / 255.0) * 255.0;
        if from.y - at.y <= DEAD_ZONE {
            assert_eq!(curve.lights, 0.0, "step {step}: within the dead zone");
        } else if curve.lights < 100.0 {
            assert!(
                (reached - pointer).abs() <= 1.0,
                "step {step}: the curve at {grabbed} is {reached}, the pointer {pointer}"
            );
            followed += 1;
        } else {
            assert!(reached < pointer, "out of range, it stops below");
        }
        // The drawn curve and its handle follow every move.
        assert!((state.get_handle_x() - grabbed).abs() < 0.01);
        assert!((state.get_handle_y() - reached).abs() < 0.01);
        assert_eq!(state.get_region(), 2);
    }
    assert!(followed >= 16, "followed {followed} steps");
    assert_eq!(curve(&ui).lights, 100.0, "past its range");
    // Back down into range, it follows again.
    let at = on_pixel(LogicalPosition::new(from.x + 16.0, from.y - 22.0), SCALE);
    ui.dispatch(WindowEvent::PointerMoved { position: at });
    let reached = curve(&ui).curves().parametric.evaluate(grabbed / 255.0) * 255.0;
    assert!((reached - from_plot(&ui, at)[1]).abs() <= 1.0, "{reached}");
    let lights = curve(&ui).lights;
    assert!((20.0..100.0).contains(&lights), "lights {lights}");
    assert_eq!(
        label(&mut ui).as_deref(),
        Some(format!("Lights +{lights}").as_str())
    );
    let handle = on_plot(&ui, [state.get_handle_x(), state.get_handle_y()]);
    assert_eq!(
        ui.pixel(
            (handle.x * SCALE).round() as u32,
            (handle.y * SCALE).round() as u32
        ),
        accent,
        "the handle on the curve"
    );
    ui.snapshot("tone-curve-retina-parametric");
    ui.release(at.x, at.y);
    ui.wait(1_000);
    ui.render();
    assert_eq!(ui.steps().0, start + 1, "one step");
    assert_eq!(ui.app.get_undo_label(), "Undo Curve Lights");
    assert_eq!((state.get_region(), state.get_handle_x()), (-1, -1.0));

    // Down over the darks: they fall, the curve with the pointer.
    let from = on_pixel(on_plot(&ui, [96.0, 96.0]), SCALE);
    let to = on_pixel(on_plot(&ui, [96.0, 70.0]), SCALE);
    ui.press(from.x, from.y);
    ui.wait(16);
    ui.dispatch(WindowEvent::PointerMoved { position: to });
    let reached = curve(&ui).curves().parametric.evaluate(96.0 / 255.0) * 255.0;
    let pointer = from_plot(&ui, to)[1];
    assert!((reached - pointer).abs() <= 1.0, "{reached} {pointer}");
    assert!(curve(&ui).darks < 0.0);
    assert_eq!(
        label(&mut ui).as_deref(),
        Some(format!("Darks {}", curve(&ui).darks).as_str())
    );
    ui.release(to.x, to.y);
    ui.wait(1_000);
    assert_eq!(ui.steps().0, start + 2);

    // A press in the plot's inset at the bottom left, where the curve is
    // pinned at black: the grab moves in to where Shadows still bends the
    // curve, and the drag moves the curve there with the pointer instead
    // of snapping Shadows to a limit.
    let from = on_pixel(on_plot(&ui, [-2.0, 2.0]), SCALE);
    let to = on_pixel(on_plot(&ui, [-2.0, 12.0]), SCALE);
    ui.press(from.x, from.y);
    assert_eq!(state.get_region(), 0, "Shadows");
    let grabbed = state.get_handle_x();
    assert!((grabbed - 63.75 / 8.0).abs() < 0.01, "grabbed {grabbed}");
    for step in 1..=4 {
        ui.wait(16);
        let t = step as f32 / 4.0;
        ui.dispatch(WindowEvent::PointerMoved {
            position: on_pixel(
                LogicalPosition::new(from.x, from.y + (to.y - from.y) * t),
                SCALE,
            ),
        });
    }
    let shadows = curve(&ui).shadows;
    assert!(shadows > 0.0 && shadows < 100.0, "shadows {shadows}");
    let reached = curve(&ui).curves().parametric.evaluate(grabbed / 255.0) * 255.0;
    let pointer = from_plot(&ui, to)[1];
    assert!((reached - pointer).abs() <= 1.0, "{reached} {pointer}");
    ui.release(to.x, to.y);
    ui.wait(1_000);
    assert_eq!(ui.steps().0, start + 3);
    assert_eq!(ui.app.get_undo_label(), "Undo Curve Shadows");

    // A click with a point of jitter, away from the curve, changes
    // nothing; so a double-click's reset undoes to the curve as it was.
    let before = curve(&ui);
    let at = on_pixel(on_plot(&ui, [215.0, 90.0]), SCALE);
    ui.press(at.x, at.y);
    for (dx, dy) in [(1.0, 0.0), (1.0, -1.0), (0.0, 1.0)] {
        ui.wait(8);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(at.x + dx, at.y + dy),
        });
    }
    assert_eq!(curve(&ui), before, "the jitter moves nothing");
    ui.release(at.x, at.y + 1.0);
    ui.wait(1_000);
    ui.render();
    assert_eq!(curve(&ui), before);
    assert_eq!(ui.steps(), (start + 3, start + 3), "and leaves no step");
    double_click(&mut ui, LogicalPosition::new(at.x + 1.0, at.y - 1.0));
    assert!(curve(&ui).is_channel_identity(CurveChannel::Parametric));
    assert_eq!(ui.steps().0, start + 4);
    assert_eq!(ui.app.get_undo_label(), "Undo Reset Tone Curve Parametric");
    ui.editor.undo();
    ui.render();
    assert_eq!(
        curve(&ui),
        before,
        "undo returns the curve before the reset"
    );
    assert_eq!(ui.steps().0, start + 3);

    // The RGB point curve: a drag away from the line (past a curve unit,
    // so a double-click adds nothing) adds the point under the pointer and
    // moves it one to one, on no grid.
    click_widget(&mut ui, "develop.tone_curve.rgb");
    assert_eq!(state.get_channel(), 1);
    assert_eq!(label(&mut ui), None, "no regions on a point curve");
    let from = on_pixel(on_plot(&ui, [70.0, 110.0]), SCALE);
    ui.press(from.x, from.y);
    for step in 1..=20 {
        ui.wait(8);
        let at = on_pixel(
            LogicalPosition::new(from.x + step as f32, from.y - step as f32 * 0.5),
            SCALE,
        );
        ui.dispatch(WindowEvent::PointerMoved { position: at });
        let [x, y] = from_plot(&ui, at);
        let points = curve(&ui).shown_points(CurveChannel::Rgb);
        assert_eq!(points.len(), 3, "step {step}: {points:?}");
        let [px, py] = points[1];
        assert!(
            (px - x).abs() <= 0.5 && (py - y).abs() <= 0.5,
            "step {step}: the point {px}, {py} is not under the pointer {x}, {y}"
        );
        let through = curve(&ui).curves().point.evaluate(px / 255.0) * 255.0;
        assert!((through - y).abs() <= 1.0, "step {step}: {through} {y}");
        assert_eq!(state.get_active(), 1);
    }
    ui.snapshot("tone-curve-retina-point");
    let at = on_pixel(LogicalPosition::new(from.x + 10.0, from.y - 10.0), SCALE);
    ui.release(at.x, at.y);
    ui.wait(1_000);
    ui.render();
    assert_eq!(ui.steps().0, start + 4);
    assert_eq!(ui.app.get_undo_label(), "Undo Tone Curve RGB");

    // Taking that point again moves it with the pointer, by as much.
    let point = curve(&ui).shown_points(CurveChannel::Rgb)[1];
    let from = on_pixel(on_plot(&ui, point), SCALE);
    let grab = from_plot(&ui, from);
    ui.press(from.x, from.y);
    for step in 1..=10 {
        ui.wait(8);
        let at = on_pixel(
            LogicalPosition::new(from.x - step as f32 * 1.5, from.y + step as f32),
            SCALE,
        );
        ui.dispatch(WindowEvent::PointerMoved { position: at });
        let [x, y] = from_plot(&ui, at);
        let [px, py] = curve(&ui).shown_points(CurveChannel::Rgb)[1];
        let expected = [point[0] + x - grab[0], point[1] + y - grab[1]];
        assert!(
            (px - expected[0]).abs() <= 0.5 && (py - expected[1]).abs() <= 0.5,
            "step {step}: {px}, {py} for {expected:?}"
        );
    }
    ui.release(from.x, from.y);
    ui.wait(1_000);
    assert_eq!(ui.steps().0, start + 5);

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
