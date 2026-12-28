//! The camera Profile section (#254) on the real window: last in the
//! panel and collapsed at first, its menu, a profile chosen by file as one
//! step, and the collapsed heading naming it.

use std::rc::Rc;

use serde_json::{Value, json};
use slint::{ComponentHandle, Model};

use super::{Harness, scroll_panel_to};
use crate::control::widgets;
use crate::{ProfileState, layout};

#[test]
fn the_profile_section_chooses_a_camera_profile_and_names_it_while_collapsed() {
    let profiles = crate::camera_profile::synthetic_profiles_for_tests();
    let workspace =
        std::env::temp_dir().join(format!("lysarkiv254-profile-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let names = |ui: &Harness| -> Vec<String> {
        ui.app
            .global::<ProfileState>()
            .get_names()
            .iter()
            .map(|name| name.to_string())
            .collect()
    };
    ui.render();

    // Collapsed at first, and without a profile nothing is said.
    let heading = scroll_panel_to(&mut ui, "develop.section.profile").to_json();
    assert_eq!(heading["expanded"], false, "{heading}");
    let headings = crate::edits::panel_headings();
    let calibration = headings
        .iter()
        .position(|heading| heading.id == "calibration")
        .expect("calibration");
    assert_eq!(
        headings[calibration + 1].id,
        crate::edits::PROFILE_HEADING,
        "Profile follows Calibration"
    );
    assert!(!shown(&ui, "develop.profile.choice"));
    assert!(!shown(&ui, "develop.profile.summary"));

    run(
        "develop.section",
        json!({ "section": "profile", "expanded": true }),
    )
    .expect("expand");
    ui.render();
    let choice = scroll_panel_to(&mut ui, "develop.profile.choice").to_json();
    assert_eq!(choice["label"], "Camera Profile", "{choice}");
    assert_eq!(names(&ui), ["None"]);
    ui.snapshot("profile-none");

    // A profile file, read where it is: one step, pinned by its hash.
    let file = profiles.join("synthetic.dcp");
    run(
        "develop.profile.set",
        json!({ "path": file.to_str().expect("UTF-8 path") }),
    )
    .expect("choose");
    ui.render();
    let chosen = ui.editor.edits.borrow().profile().clone();
    assert_eq!(chosen.name, "Lysarkiv Synthetic");
    assert_eq!(chosen.hash.len(), 64);
    assert_eq!(ui.app.get_undo_label(), "Undo Profile: Lysarkiv Synthetic");
    assert_eq!(names(&ui), ["None", "Lysarkiv Synthetic"]);
    assert_eq!(ui.app.global::<ProfileState>().get_index(), 1);
    assert!(!shown(&ui, "develop.profile.missing"));
    ui.snapshot("profile-synthetic");

    // Collapsed, the heading names it.
    run(
        "develop.section",
        json!({ "section": "profile", "expanded": false }),
    )
    .expect("collapse");
    ui.render();
    let summary = scroll_panel_to(&mut ui, "develop.profile.summary").to_json();
    assert_eq!(summary["label"], "Lysarkiv Synthetic", "{summary}");
    assert!(
        summary.get("description").is_none_or(|text| text == ""),
        "{summary}"
    );

    // A missing profile says so once: "Missing" as the label, the name only
    // in the description (#398).
    ui.app.global::<ProfileState>().set_missing(true);
    ui.render();
    let missing = scroll_panel_to(&mut ui, "develop.profile.summary").to_json();
    assert_eq!(missing["label"], "Missing", "{missing}");
    assert_eq!(
        missing["description"], "Missing: Lysarkiv Synthetic",
        "{missing}"
    );
    ui.app.global::<ProfileState>().set_missing(false);
    ui.render();

    // None from the menu's parameters takes it away again.
    let state = ui.app.global::<ProfileState>();
    let none = state.get_params().row_data(0).expect("None's parameters");
    run(
        "develop.profile.set",
        serde_json::from_str(&none).expect("JSON"),
    )
    .expect("none");
    ui.render();
    assert!(ui.editor.edits.borrow().profile().is_default());
    assert_eq!(ui.app.get_undo_label(), "Undo No Profile");
    assert!(!shown(&ui, "develop.profile.summary"));
    ui.editor.undo();
    ui.render();
    assert_eq!(
        ui.editor.edits.borrow().profile().name,
        "Lysarkiv Synthetic"
    );

    let _ = std::fs::remove_dir_all(&workspace);
}
