use super::*;

pub(super) fn spot_tool_adds_moves_resizes_removes_and_cancels() {
    use crate::control::widgets;

    let workspace = std::env::temp_dir().join(format!("desktop-spot-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.raf");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");

    let mut ui = Harness::new(&catalog, &source);
    ui.editor.develop.set_test_photo(develop::TestPhoto {
        stored: IMAGE,
        orientation: develop_pyramid::Orientation::NORMAL,
        default_crop: None,
        lens: None,
        dynamic_range: None,
        chromatic: false,
    });
    let app = ui.app.clone_strong();
    let spot = app.global::<SpotState>();
    let spots = |ui: &Harness| ui.editor.edits.borrow().spots().to_vec();
    let label = |ui: &Harness| ui.editor.edits.borrow().undo_label().map(str::to_owned);

    // Q opens the tool; Esc without changes records nothing.
    ui.key('q');
    assert!(spot.get_active());
    assert_eq!(spot.get_mode(), "heal");
    ui.press_key(Key::Escape);
    assert!(!spot.get_active());
    assert!(
        !ui.app.global::<LibraryState>().get_active(),
        "Esc stays in Develop"
    );
    assert_eq!(ui.steps(), (0, 0));

    // A click on the photo adds a healed spot at the brush size, with a
    // source beside it: one step.
    ui.key('q');
    ui.render();
    let canvas = widgets::find(&ui.app, "spot.canvas").expect("canvas");
    let centre = canvas.point(0.5, 0.5);
    ui.click(centre.x, centre.y);
    assert_eq!(spots(&ui).len(), 1, "{:?}", spots(&ui));
    assert_eq!(ui.steps(), (1, 1));
    assert_eq!(label(&ui).as_deref(), Some("Add Spot"));
    let added = spots(&ui)[0];
    assert_eq!(added.mode, image_domain::SpotMode::Heal);
    assert!(
        (added.x - 0.5).abs() < 0.02 && (added.y - 0.5).abs() < 0.02,
        "{added:?}"
    );
    assert_ne!((added.x, added.y), (added.source_x, added.source_y));
    assert_eq!(spot.get_count(), 1);
    assert!(spot.get_selected());
    ui.snapshot("spot-1-added");

    // Dragging the spot moves it (its source stays): one step.
    ui.press(centre.x, centre.y);
    for step in 1..=4 {
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(centre.x + 15.0 * step as f32, centre.y),
        });
    }
    ui.release(centre.x + 60.0, centre.y);
    ui.wait(1_000);
    let moved = spots(&ui)[0];
    assert!(moved.x > added.x, "{moved:?}");
    assert_eq!(
        (moved.source_x, moved.source_y),
        (added.source_x, added.source_y)
    );
    assert_eq!(ui.steps(), (2, 2));
    assert_eq!(label(&ui).as_deref(), Some("Move Spot"));

    // C clones, + grows the selected spot; each is a step.
    ui.key('c');
    assert_eq!(spots(&ui)[0].mode, image_domain::SpotMode::Clone);
    assert_eq!(spot.get_mode(), "clone");
    assert_eq!(label(&ui).as_deref(), Some("Spot Mode"));
    ui.key('+');
    assert!(spots(&ui)[0].radius > moved.radius);
    assert_eq!(label(&ui).as_deref(), Some("Resize Spot"));
    assert_eq!(ui.steps(), (4, 4));

    // The feather slider previews and commits on release.
    spot.invoke_feather_changed(80.0);
    assert_eq!(ui.steps(), (4, 4), "a slider drag previews");
    spot.invoke_slider_released();
    assert_eq!(label(&ui).as_deref(), Some("Spot Feather"));
    assert!((spots(&ui)[0].feather - 0.8).abs() < 1e-6);
    assert_eq!(ui.steps(), (5, 5));

    // Delete removes it; undo brings it back and keeps the tool open.
    ui.press_key(Key::Delete);
    assert!(spots(&ui).is_empty());
    assert_eq!(label(&ui).as_deref(), Some("Remove Spot"));
    ui.app.invoke_undo();
    assert!(spot.get_active(), "undo keeps the tool open");
    assert_eq!(spots(&ui).len(), 1);

    // While the tool is open it takes every key (G does not leave
    // Develop); Esc undoes everything since it opened.
    ui.key('g');
    assert!(spot.get_active());
    assert!(!ui.app.global::<LibraryState>().get_active());
    ui.press_key(Key::Escape);
    assert!(!spot.get_active());
    assert!(spots(&ui).is_empty());
    assert_eq!(ui.steps().0, 0);

    // Return keeps them: open, add, Done.
    ui.key('q');
    ui.click(centre.x, centre.y);
    ui.press_key(Key::Return);
    assert!(!spot.get_active());
    assert_eq!(spots(&ui).len(), 1);
    assert_eq!(
        ui.editor
            .edits
            .borrow()
            .document()
            .committed()
            .adjustments
            .spots
            .len(),
        1
    );

    // Opening the crop tool finishes the spot tool, and vice versa.
    ui.key('q');
    ui.key('r');
    assert!(!spot.get_active());
    assert!(app.global::<CropState>().get_active());
    ui.key('q');
    assert!(spot.get_active());
    assert!(!app.global::<CropState>().get_active());
    ui.press_key(Key::Escape);
    assert_eq!(spots(&ui).len(), 1, "both swaps kept the spot");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(spot_checks;
    spot_tool_adds_moves_resizes_removes_and_cancels,
);
