//! The Develop panel's own layout (#382): a heading held, then dragged,
//! moves its section; the menu a right-click opens hides and shows
//! sections and resets the layout; and the layout is kept app-wide,
//! across a restart.

use super::*;
use crate::control::widgets;
use crate::develop::panel_layout;
use crate::{PanelLayoutState, layout};
use serde_json::{Value, json};

fn launch(catalog: &Path, source: &Path) -> Harness {
    let mut ui = Harness::new(catalog, source);
    layout::install(&ui.app, &ui.editor.commands, Some(catalog), || {});
    // Tall enough for every heading to show.
    ui.resize(1440, 2400);
    ui
}

/// The sections that show, in the panel's order.
fn shown(ui: &Harness) -> Vec<String> {
    ui.app
        .global::<PanelLayoutState>()
        .get_sections()
        .iter()
        .filter(|section| section.shown)
        .map(|section| section.id.to_string())
        .collect()
}

/// The headings on screen, top to bottom.
fn headings_on_screen(ui: &Harness) -> Vec<String> {
    let mut found: Vec<(f32, String)> = panel_layout::sections()
        .into_iter()
        .filter_map(|section| {
            let widget = widgets::find(&ui.app, &format!("develop.section.{}", section.id)).ok()?;
            Some((widget.rect().1, section.id))
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|(_, id)| id).collect()
}

fn heading_point(ui: &Harness, id: &str, fy: f32) -> LogicalPosition {
    widgets::find(&ui.app, &format!("develop.section.{id}"))
        .unwrap_or_else(|error| panic!("{error}"))
        .point(0.3, fy)
}

/// Presses heading `id`, holds it for `hold` ms, then drags it in steps
/// to `to` and lets go.
fn drag_heading(ui: &mut Harness, id: &str, hold: u64, to: LogicalPosition) {
    let from = heading_point(ui, id, 0.5);
    ui.press(from.x, from.y);
    ui.render();
    ui.wait(hold);
    ui.render();
    for step in 1..=8 {
        let t = step as f32 / 8.0;
        let at = LogicalPosition::new(from.x, from.y + (to.y - from.y) * t);
        ui.dispatch(WindowEvent::PointerMoved { position: at });
        ui.wait(16);
        ui.render();
    }
    ui.release(to.x, to.y);
    ui.wait(1_000);
    ui.render();
}

fn right_click(ui: &mut Harness, at: LogicalPosition) {
    ui.dispatch(WindowEvent::PointerMoved { position: at });
    ui.dispatch(WindowEvent::PointerPressed {
        position: at,
        button: PointerEventButton::Right,
    });
    ui.wait(40);
    ui.dispatch(WindowEvent::PointerReleased {
        position: at,
        button: PointerEventButton::Right,
    });
    ui.wait(1_000);
    ui.render();
}

/// Right-clicks heading `on` and chooses `title` in the section menu;
/// returns whether it was checked.
fn choose(ui: &mut Harness, on: &str, title: &str) -> bool {
    let at = heading_point(ui, on, 0.5);
    right_click(ui, at);
    let (at, checked) = popup_item(ui, title).unwrap_or_else(|| panic!("no {title} in the menu"));
    ui.click(at.x, at.y);
    ui.render();
    checked
}

#[test]
fn sections_move_by_a_held_drag_hide_from_the_menu_and_survive_a_restart() {
    crate::assert_test_mode();
    let dir = std::env::temp_dir().join(format!("pwl-panel-layout-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("catalog.sqlite3");
    let source = dir.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();
    let defaults: Vec<String> = panel_layout::sections()
        .into_iter()
        .map(|section| section.id)
        .collect();

    let mut ui = launch(&catalog, &source);
    assert_eq!(shown(&ui), defaults);
    assert_eq!(headings_on_screen(&ui), defaults, "every section, in order");
    let label = |id: &str| panel_layout::label(id).unwrap();
    let (first, third) = (defaults[0].clone(), defaults[2].clone());

    // A quick drag on a heading moves nothing, and a click still folds it.
    let expanded = |ui: &Harness, id: &str| {
        widgets::find(&ui.app, &format!("develop.section.{id}"))
            .unwrap()
            .to_json()["expanded"]
            == true
    };
    let was = expanded(&ui, &third);
    let above = heading_point(&ui, &first, 0.2);
    drag_heading(&mut ui, &third, 0, above);
    assert_eq!(shown(&ui), defaults, "no hold, no move");
    let at = heading_point(&ui, &third, 0.5);
    ui.click(at.x, at.y);
    ui.render();
    assert_ne!(expanded(&ui, &third), was, "a click folds");
    ui.click(at.x, at.y);
    ui.render();

    // Held, then dragged above the first heading: the third section goes
    // first, on screen too, and its fold is unchanged.
    let was = expanded(&ui, &third);
    let above = heading_point(&ui, &first, 0.2);
    drag_heading(&mut ui, &third, 500, above);
    ui.snapshot("panel-layout-moved");
    let mut moved = defaults.clone();
    let section = moved.remove(2);
    moved.insert(0, section);
    assert_eq!(shown(&ui), moved);
    assert_eq!(headings_on_screen(&ui), moved);
    assert_eq!(expanded(&ui, &third), was, "the drag does not fold it");

    // The menu hides a section: its heading goes, the others stay.
    assert!(choose(&mut ui, "light", label("effects")), "shown: checked");
    assert!(!shown(&ui).contains(&"effects".to_owned()));
    assert!(widgets::find(&ui.app, "develop.section.effects").is_err());
    assert!(widgets::find(&ui.app, "develop.panel.hidden_changes").is_err());
    // A hidden section's settings still apply, and a note says so.
    ui.app
        .invoke_control_changed("effects.vignette".into(), -40.0);
    ui.app.invoke_control_released("effects.vignette".into());
    ui.render();
    let note = widgets::find(&ui.app, "develop.panel.hidden_changes").expect("the note");
    assert!(
        note.to_json().to_string().contains(label("effects")),
        "{}",
        note.to_json()
    );
    ui.snapshot("panel-layout-hidden");
    let stored = std::fs::read_to_string(catalog.with_extension("preferences")).unwrap();
    assert!(
        stored.contains("develop.panel.hidden=effects\n"),
        "{stored}"
    );
    assert!(stored.contains("develop.panel.order="), "{stored}");
    drop(ui);

    // A restart keeps the layout.
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut ui = launch(&catalog, &source);
                let mut expected = moved.clone();
                expected.retain(|id| id != "effects");
                assert_eq!(shown(&ui), expected, "kept app-wide");
                assert_eq!(headings_on_screen(&ui), expected);
                assert!(
                    !choose(&mut ui, "light", label("effects")),
                    "hidden: unchecked"
                );
                assert!(shown(&ui).contains(&"effects".to_owned()));
                assert!(widgets::find(&ui.app, "develop.section.effects").is_ok());

                // Reset Panel Layout puts everything back.
                let at = heading_point(&ui, "light", 0.5);
                right_click(&mut ui, at);
                ui.snapshot("panel-layout-menu");
                let (at, _) = popup_item(&ui, "Reset Panel Layout").expect("reset");
                ui.click(at.x, at.y);
                ui.render();
                assert_eq!(shown(&ui), defaults);
                assert_eq!(headings_on_screen(&ui), defaults);
                let stored =
                    std::fs::read_to_string(catalog.with_extension("preferences")).unwrap();
                assert!(!stored.contains("develop.panel."), "{stored}");
            })
            .join()
            .expect("relaunch");
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_hidden_section_changed_beyond_its_sliders_gets_the_note() {
    crate::assert_test_mode();
    let dir = std::env::temp_dir().join(format!("pwl-panel-note-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("catalog.sqlite3");
    let source = dir.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();

    let mut ui = launch(&catalog, &source);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |command: &str, params: Value| {
        commands.execute(command, &params).expect(command);
    };
    let note = |ui: &Harness| {
        widgets::find(&ui.app, "develop.panel.hidden_changes")
            .ok()
            .map(|note| note.to_json().to_string())
    };
    run(
        "develop.panel.show",
        json!({ "section": "tone_curve", "shown": false }),
    );
    ui.render();
    assert_eq!(note(&ui), None, "nothing changed yet");
    // Only a point curve: no slider of Tone Curve moves.
    run(
        "develop.tone_curve.points",
        json!({ "channel": "rgb", "points": "0:0,64:80,255:255" }),
    );
    ui.render();
    let text = note(&ui).expect("the note");
    assert!(text.contains("Tone Curve"), "{text}");
    run(
        "develop.tone_curve.points",
        json!({ "channel": "rgb", "points": "off" }),
    );
    ui.render();
    assert_eq!(note(&ui), None, "back to the straight line");
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}
