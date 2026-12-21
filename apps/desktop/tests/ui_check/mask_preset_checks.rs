use super::*;

/// Mask presets (#417) in the Masks panel: ＋ names the selected mask's
/// edits and saves them app-wide (typing the name never reaches the
/// tool's keys); a click applies a preset to another mask as one undo
/// step; a double-click renames it and × deletes it. The presets live in
/// the per-user folder, not the catalog.
pub(super) fn mask_presets_save_apply_rename_and_delete_in_the_panel() {
    use crate::control::widgets;
    use develop_settings::mask_presets::{DEFAULT_GROUP, MASK_PRESETS_DIR, MaskPresetStore};

    let (mut ui, workspace, _) = crop_view_harness("mask-presets-check");
    let root = workspace.join("user");
    ui.editor.presets.borrow_mut().set_root(Some(&root));
    let app = ui.app.clone_strong();
    let state = app.global::<MaskState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |name: &str, params: serde_json::Value| commands.execute(name, &params);
    let store = MaskPresetStore::in_dir(&root);
    let masks = |ui: &Harness| ui.editor.edits.borrow().masks().to_vec();
    let label = |ui: &Harness| ui.editor.edits.borrow().undo_label().map(str::to_owned);
    let labels = |state: &MaskState| {
        state
            .get_presets()
            .iter()
            .map(|row| row.label.to_string())
            .collect::<Vec<_>>()
    };

    run("develop.mask.add", serde_json::json!({ "kind": "linear" })).expect("linear");
    run(
        "develop.mask.set",
        serde_json::json!({ "exposure": -0.5, "highlights": -30, "texture": 20 }),
    )
    .expect("edits");
    let edits = masks(&ui)[0].edits;
    ui.key('m');
    ui.render();
    run("develop.mask.select", serde_json::json!({ "index": 0 })).expect("select");
    ui.render();
    assert!(state.get_presets().iter().next().is_none(), "none yet");

    // ＋ opens the name field with the mask's name, selected: typing
    // replaces it, and its letters (O, S, …) are the field's, not the
    // tool's.
    scroll_panel_to(&mut ui, "mask.preset.new");
    click_widget(&mut ui, "mask.preset.new");
    assert_eq!(state.get_naming(), "save");
    let field = widgets::find(&ui.app, "mask.preset.name").expect("name field");
    assert_eq!(field.to_json()["value"], "Linear 1");
    type_text(&ui, "Soft Burn");
    ui.press_key(Key::Return);
    ui.render();
    assert!(state.get_active(), "the tool stays open");
    assert!(!state.get_overlay(), "O went to the field");
    assert_eq!(state.get_naming(), "");
    assert!(widgets::find(&ui.app, "mask.preset.name").is_err());
    let saved = store.find("Soft Burn", Some(DEFAULT_GROUP)).expect("saved");
    assert_eq!(saved.preset.as_ref().expect("readable").edits(), edits);
    assert!(
        saved
            .path
            .starts_with(root.join(MASK_PRESETS_DIR).join(DEFAULT_GROUP)),
        "app-wide, not in the catalog: {}",
        saved.path.display()
    );
    assert_eq!(labels(&state), [DEFAULT_GROUP, "Soft Burn"]);
    let current = state.get_presets().row_data(1).expect("preset row");
    assert!(current.current, "it holds the selected mask's edits");
    assert_eq!(state.get_chosen_preset(), 1);
    ui.snapshot("mask-presets-saved");

    // Esc in the name field closes it, not the tool.
    click_widget(&mut ui, "mask.preset.new");
    assert_eq!(state.get_naming(), "save");
    ui.press_key(Key::Escape);
    ui.render();
    assert!(state.get_active(), "Esc in the field keeps the tool open");
    assert_eq!(state.get_naming(), "", "Esc closes the field");
    assert!(store.find("Linear 1", None).is_err(), "and saves nothing");

    // A new radial mask, then a click on the preset: one step that sets
    // its edits and keeps its shape and Amount.
    run("develop.mask.add", serde_json::json!({ "kind": "radial" })).expect("radial");
    run("develop.mask.set", serde_json::json!({ "amount": 60 })).expect("amount");
    ui.render();
    assert_eq!(state.get_selected(), 1);
    assert_eq!(state.get_chosen_preset(), -1, "the radial mask has none");
    let shape = masks(&ui)[1].shape;
    let steps = ui.steps().0;
    scroll_panel_to(&mut ui, "mask.preset.row.1");
    click_widget(&mut ui, "mask.preset.row.1");
    assert_eq!(ui.steps().0, steps + 1);
    assert_eq!(label(&ui).as_deref(), Some("Apply Mask Preset ‘Soft Burn’"));
    let applied = &masks(&ui)[1];
    assert_eq!(applied.edits, edits);
    assert_eq!((applied.shape, applied.amount), (shape, 60.0));
    assert!(state.get_presets().row_data(1).expect("row").current);
    // Applying it again changes nothing and adds no step.
    run(
        "develop.mask.preset.apply",
        serde_json::json!({ "name": "Soft Burn" }),
    )
    .expect("again");
    assert_eq!(ui.steps().0, steps + 1);
    run("edit.undo", serde_json::json!({})).expect("undo");
    assert!(masks(&ui)[1].edits.is_none());
    run("edit.redo", serde_json::json!({})).expect("redo");
    assert_eq!(masks(&ui)[1].edits, edits);

    // Rename: the field opens with the name in a fresh editor.
    state.invoke_preset_rename(1);
    ui.render();
    assert_eq!(state.get_naming(), "rename");
    let field = widgets::find(&ui.app, "mask.preset.name").expect("rename field");
    assert_eq!(field.to_json()["value"], "Soft Burn");
    type_text(&ui, "Burn");
    ui.press_key(Key::Return);
    ui.render();
    assert!(store.find("Soft Burn", None).is_err());
    assert!(store.find("Burn", Some(DEFAULT_GROUP)).is_ok());
    assert_eq!(labels(&state), [DEFAULT_GROUP, "Burn"]);

    // A group closes and opens again.
    click_widget(&mut ui, "mask.preset.row.0");
    assert_eq!(labels(&state), [format!("{DEFAULT_GROUP} (1)")]);
    click_widget(&mut ui, "mask.preset.row.0");
    assert_eq!(labels(&state), [DEFAULT_GROUP, "Burn"]);

    // × deletes the preset just applied (and renamed), but only on a
    // second click: there is no undo. Anything else in between disarms it.
    assert_eq!(state.get_chosen_preset(), 1);
    click_widget(&mut ui, "mask.preset.delete");
    assert!(state.get_delete_armed(), "the first click asks");
    assert!(store.find("Burn", None).is_ok(), "and deletes nothing");
    assert!(ui.app.get_status_label().contains("again"));
    click_widget(&mut ui, "mask.preset.row.0");
    click_widget(&mut ui, "mask.preset.row.0");
    assert!(!state.get_delete_armed(), "a group toggle disarms it");
    // So does any change to the mask, or another mask, while the preset
    // still holds its edits: a later click asks again.
    click_widget(&mut ui, "mask.preset.delete");
    run("develop.mask.set", serde_json::json!({ "amount": 50 })).expect("amount");
    ui.render();
    assert_eq!(state.get_chosen_preset(), 1, "Amount is not an edit");
    assert!(!state.get_delete_armed(), "changing Amount disarms it");
    click_widget(&mut ui, "mask.preset.delete");
    run("develop.mask.select", serde_json::json!({ "index": 0 })).expect("other");
    run("develop.mask.select", serde_json::json!({ "index": 1 })).expect("back");
    ui.render();
    assert!(!state.get_delete_armed(), "another mask disarms it");
    click_widget(&mut ui, "mask.preset.delete");
    run("develop.mask.invert", serde_json::json!({})).expect("invert");
    ui.render();
    assert!(!state.get_delete_armed(), "inverting the mask disarms it");
    assert!(store.find("Burn", None).is_ok(), "none of that deleted it");
    click_widget(&mut ui, "mask.preset.delete");
    assert!(store.find("Burn", None).is_ok());
    click_widget(&mut ui, "mask.preset.delete");
    assert!(!state.get_delete_armed());
    assert!(store.list().is_empty());
    assert!(state.get_presets().iter().next().is_none());
    assert_eq!(state.get_chosen_preset(), -1);
    assert_eq!(
        masks(&ui)[1].edits,
        edits,
        "deleting keeps the mask's edits"
    );
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(mask_preset_checks;
    mask_presets_save_apply_rename_and_delete_in_the_panel,
);
