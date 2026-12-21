//! Bringing looks over from Lightroom and Camera Raw (#368) on the real
//! window: the Import from Lightroom / Camera Raw… review, Settings ›
//! Profiles' commands, and the Profile section's notes for a profile that
//! is not here.

use std::path::Path;
use std::rc::Rc;

use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{Harness, scroll_panel_to};
use crate::control::widgets;
use crate::{MigrateState, ProfileState, layout};

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    std::fs::write(path, bytes).expect("write");
}

fn dcp(name: &str, camera: &str) -> Vec<u8> {
    camera_profiles::write(&camera_profiles::synthetic_parts(name, camera, 1.0))
}

/// A made-up backup: two profiles, a develop preset, two local adjustment
/// presets (one with Lightroom's own `local_…` keys) and a stray file.
fn backup(root: &Path) {
    write(
        &root.join("CameraProfiles/Synthetic Film - F.dcp"),
        &dcp("Synthetic Film", "Fujifilm X-T5"),
    );
    write(
        &root.join("CameraProfiles/Synthetic Film - N.dcp"),
        &dcp("Synthetic Film", "Nikon Z 6"),
    );
    write(
        &root.join("Develop Presets/Film/Warm.lrtemplate"),
        b"s = { title = \"Synthetic Warm\", type = \"Develop\", value = { settings = { Exposure2012 = 0.3, Temperature = 5600 } } }",
    );
    write(
        &root.join("Local Adjustment Presets/Dodge.lrtemplate"),
        b"s = { title = \"Dodge\", type = \"LocalizedAdjustmentPreset\", value = { settings = { Exposure = 0.3 } } }",
    );
    write(
        &root.join("Local Adjustment Presets/Synthetic Lift.lrtemplate"),
        include_bytes!(
            "../../../../crates/preset-import/tests/local-fixtures/Synthetic Lift.lrtemplate"
        ),
    );
    write(&root.join("readme.txt"), b"not a look");
}

#[test]
fn the_lightroom_review_lists_kinds_imports_the_ticked_ones_once() {
    let workspace = std::env::temp_dir().join(format!("pwl368-migrate-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let user = workspace.join("user");
    let found = workspace.join("Backup");
    backup(&found);

    let mut ui = Harness::new(&catalog, &source);
    ui.editor.set_data_root(Some(&user));
    crate::camera_profile::store::install(&ui.app, &ui.editor);
    crate::migrate::install(&ui.app, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let review = |ui: &Harness| crate::migrate::inspect(&ui.editor);
    // The scan and the import run on a thread; wait for them.
    let finish = |ui: &Harness| crate::migrate::pump(&ui.app, &ui.editor, true);

    run(
        "migrate.open",
        json!({ "path": found.to_str().expect("utf-8") }),
    )
    .expect("open");
    finish(&ui);
    ui.render();
    assert!(ui.app.global::<MigrateState>().get_open());
    assert!(widgets::find(&ui.app, "migrate.dialog").is_ok());
    let shown = review(&ui);
    let kind = |shown: &Value, id: &str| {
        shown["kinds"]
            .as_array()
            .expect("kinds")
            .iter()
            .find(|kind| kind["id"] == id)
            .cloned()
            .unwrap_or(Value::Null)
    };
    assert_eq!(kind(&shown, "profiles")["found"], 2, "{shown}");
    assert_eq!(kind(&shown, "presets")["new"], 1, "{shown}");
    assert_eq!(kind(&shown, "local_adjustments")["new"], 2, "{shown}");
    assert_eq!(
        kind(&shown, "local_adjustments")["reason"],
        "as mask presets; not carried: Dehaze (1), Luminance Noise (1), Sharpness (1), \
         Toning Luminance (1)"
    );
    assert_eq!(kind(&shown, "other")["found"], 1);
    assert_eq!(shown["to_import"], 5);
    let profiles_box = widgets::find(&ui.app, "migrate.kind.profiles")
        .expect("profiles checkbox")
        .to_json();
    assert_eq!(profiles_box["checked"], true, "{profiles_box}");
    // Nothing is written until the import.
    assert!(!user.join("Profiles").exists());

    // Unticking presets leaves them out; the button counts what is left.
    run("migrate.toggle", json!({ "kind": "presets", "on": false })).expect("toggle");
    ui.render();
    assert_eq!(review(&ui)["to_import"], 4);
    assert_eq!(
        ui.app.global::<MigrateState>().get_import_label(),
        "Import 4"
    );
    assert!(
        run("migrate.toggle", json!({ "kind": "other", "on": true })).is_err(),
        "skipped kinds cannot be ticked"
    );
    run("migrate.import", Value::Null).expect("import");
    finish(&ui);
    ui.render();
    assert!(!ui.app.global::<MigrateState>().get_open());
    assert_eq!(
        ui.app.get_status_label(),
        "Imported 2 profiles, 2 mask presets"
    );
    // The local adjustment preset is a mask preset now, in the folder's
    // group, its exposure on the ±4 EV slider.
    let masks = crate::mask_presets::inspect(&ui.editor);
    let folder = &masks["folders"][0];
    assert_eq!(folder["group"], "Lightroom", "{masks}");
    assert_eq!(folder["presets"][0]["name"], "Dodge", "{masks}");
    let exposure = folder["presets"][0]["edits"]["exposure"].as_f64();
    assert!(
        exposure.is_some_and(|ev| (ev - 1.2).abs() < 1e-4),
        "{masks}"
    );
    // Lightroom's own keys: exposure ×4 (EV), the rest ×100.
    let lift = &folder["presets"][1];
    assert_eq!(lift["name"], "Synthetic Lift", "{masks}");
    let near = |key: &str, expected: f64| {
        lift["edits"][key]
            .as_f64()
            .is_some_and(|value| (value - expected).abs() < 1e-3)
    };
    assert!(
        near("exposure", 0.5) && near("highlights", -40.0),
        "{masks}"
    );
    assert!(
        near("temperature", 10.0) && near("clarity", -15.0),
        "{masks}"
    );
    let store = ui.editor.profiles.borrow().inspect();
    assert_eq!(
        store["profiles"].as_array().map(Vec::len),
        Some(2),
        "{store}"
    );
    assert!(
        ui.editor
            .presets
            .borrow()
            .folders()
            .iter()
            .all(|folder| folder.presets.is_empty())
    );

    // A second run finds the profiles there; the preset is still new.
    run(
        "migrate.open",
        json!({ "path": found.to_str().expect("utf-8") }),
    )
    .expect("again");
    finish(&ui);
    let again = review(&ui);
    assert_eq!(kind(&again, "profiles")["new"], 0, "{again}");
    assert_eq!(kind(&again, "presets")["new"], 1, "{again}");
    run("migrate.import", Value::Null).expect("presets");
    finish(&ui);
    assert_eq!(ui.app.get_status_label(), "Imported 1 preset");
    run(
        "migrate.open",
        json!({ "path": found.to_str().expect("utf-8") }),
    )
    .expect("third");
    finish(&ui);
    ui.render();
    assert_eq!(
        review(&ui)["problem"],
        "Nothing new to import: everything found is already here or skipped."
    );
    assert!(run("migrate.import", Value::Null).is_err());
    run("migrate.close", Value::Null).expect("close");
    ui.render();
    assert!(!ui.app.global::<MigrateState>().get_open());
    assert!(widgets::find(&ui.app, "migrate.dialog").is_err());

    // Cancel while the scan runs: the review closes at once and its
    // thread stops; nothing is left running.
    run(
        "migrate.open",
        json!({ "path": found.to_str().expect("utf-8") }),
    )
    .expect("open to cancel");
    run("migrate.close", Value::Null).expect("cancel");
    ui.render();
    assert!(!crate::migrate::busy(&ui.editor));
    assert!(!ui.app.global::<MigrateState>().get_open());

    // Cancel during an import: the dialog closes, but the import counts as
    // running (ui.settle waits, no other import starts) until its worker
    // has stopped and said what it copied.
    for number in 0..20 {
        write(
            &found.join(format!("Develop Presets/More/Look {number}.lrtemplate")),
            format!(
                "s = {{ title = \"Synthetic Look {number}\", type = \"Develop\", value = {{ settings = {{ Exposure2012 = 0.{number} }} }} }}"
            )
            .as_bytes(),
        );
    }
    use std::sync::atomic::Ordering;
    // A worker asks for a wake-up when it ends, a panic too; the app's
    // event loop then pumps. Here: wait for that request, then pump.
    let ended = || crate::migrate::WORKERS_ENDED.load(Ordering::Acquire);
    let wait_ended = |before: usize| {
        for _ in 0..400 {
            if ended() > before {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the worker never asked for a wake-up");
    };
    let settle = |ui: &mut Harness, before: usize| {
        wait_ended(before);
        crate::migrate::pump(&ui.app, &ui.editor, false);
        ui.render();
    };
    let path = json!({ "path": found.to_str().expect("utf-8") });
    run("migrate.open", path.clone()).expect("open to stop");
    finish(&ui);
    assert_eq!(review(&ui)["to_import"], 20);
    // The worker is held before its first file, so it is certainly still
    // running when Cancel comes.
    crate::migrate::HOLD_WORKERS.store(true, Ordering::Release);
    run("migrate.import", Value::Null).expect("import to stop");
    run("migrate.close", Value::Null).expect("stop");
    ui.render();
    assert!(!ui.app.global::<MigrateState>().get_open());
    assert!(crate::migrate::busy(&ui.editor), "still stopping");
    assert_eq!(review(&ui)["stopping"], true);
    assert!(
        run("migrate.open", path.clone()).is_err(),
        "no new import while one is stopping"
    );
    assert!(run("migrate.import", Value::Null).is_err());
    assert!(
        run("migrate.close", Value::Null).is_err(),
        "already closing"
    );
    crate::migrate::HOLD_WORKERS.store(false, Ordering::Release);
    finish(&ui);
    assert!(!crate::migrate::busy(&ui.editor));
    assert!(review(&ui).is_null());
    assert_eq!(
        ui.app.get_status_label(),
        "Nothing new to import; stopped before the rest"
    );
    assert!(
        !user.join("Presets/More").exists(),
        "nothing written after the stop"
    );

    // Cancel after the worker has ended: Cancel takes in what it did.
    run("migrate.open", path.clone()).expect("open again");
    finish(&ui);
    assert_eq!(review(&ui)["to_import"], 20);
    let before = ended();
    run("migrate.import", Value::Null).expect("import to the end");
    wait_ended(before);
    run("migrate.close", Value::Null).expect("cancel after the end");
    assert!(!crate::migrate::busy(&ui.editor));
    assert!(review(&ui).is_null());
    assert_eq!(ui.app.get_status_label(), "Imported 20 presets");
    assert!(user.join("Presets/More").is_dir());

    // A worker that dies (a panic) never leaves the review stuck: the
    // scan's dialog closes, an import says so and keeps what it copied,
    // and Cancel after the panic finds it gone. A new import then works.
    let panic_next = || {
        crate::migrate::PANIC_NEXT_WORKER.store(true, Ordering::Release);
    };
    panic_next();
    let before = ended();
    run("migrate.open", path.clone()).expect("open, scan dies");
    settle(&mut ui, before);
    assert!(!crate::migrate::busy(&ui.editor));
    assert!(review(&ui).is_null());
    assert!(!ui.app.global::<MigrateState>().get_open());
    assert_eq!(
        ui.app.get_status_label(),
        "Looking for Lightroom and Camera Raw files stopped unexpectedly."
    );
    for cancel in [false, true] {
        write(
            &found.join(format!("Develop Presets/Died/Look {cancel}.lrtemplate")),
            format!(
                "s = {{ title = \"Synthetic Died {cancel}\", type = \"Develop\", value = {{ settings = {{ Contrast2012 = 7 }} }} }}"
            )
            .as_bytes(),
        );
        run("migrate.open", path.clone()).expect("open, import dies");
        finish(&ui);
        let expected = if cancel { 2 } else { 1 };
        assert_eq!(review(&ui)["to_import"], expected);
        panic_next();
        let before = ended();
        run("migrate.import", Value::Null).expect("import dies");
        if cancel {
            // Cancel after the worker has died, before its wake-up runs:
            // Cancel itself takes it in.
            wait_ended(before);
            run("migrate.close", Value::Null).expect("cancel");
            assert!(!crate::migrate::busy(&ui.editor), "Cancel took it in");
            ui.render();
        } else {
            settle(&mut ui, before);
        }
        assert!(!crate::migrate::busy(&ui.editor), "cancel {cancel}");
        assert!(review(&ui).is_null());
        assert!(!ui.app.global::<MigrateState>().get_open());
        assert_eq!(
            ui.app.get_status_label(),
            "The import stopped unexpectedly; what was copied stays."
        );
    }
    run("migrate.open", path.clone()).expect("a new review opens");
    finish(&ui);
    assert_eq!(review(&ui)["to_import"], 2);
    run("migrate.import", Value::Null).expect("a new import runs");
    finish(&ui);
    assert_eq!(ui.app.get_status_label(), "Imported 2 presets");
    assert!(!crate::migrate::busy(&ui.editor));
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn settings_profiles_imports_lists_and_removes_with_a_note() {
    let workspace = std::env::temp_dir().join(format!("pwl368-profiles-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let user = workspace.join("user");
    let file = workspace.join("Synthetic Film.dcp");
    std::fs::write(&file, dcp("Synthetic Film", "Nikon Z 6")).expect("dcp");
    let mut adobe = camera_profiles::synthetic_parts("Adobe Standard", "Nikon Z 6", 1.0);
    adobe.copyright = Some("Copyright 2024 Adobe Systems".to_owned());
    let adobe_file = workspace.join("Adobe Standard.dcp");
    std::fs::write(&adobe_file, camera_profiles::write(&adobe)).expect("adobe");

    let ui = Harness::new(&catalog, &source);
    ui.editor.set_data_root(Some(&user));
    crate::camera_profile::store::install(&ui.app, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params);
    let store = |ui: &Harness| ui.editor.profiles.borrow().inspect();

    run(
        "profiles.import",
        json!({ "path": file.to_str().expect("utf-8") }),
    )
    .expect("import");
    assert!(user.join("Profiles/Nikon Z 6/Synthetic Film.dcp").is_file());
    assert_eq!(ui.app.get_status_label(), "Imported 1 profile");
    // Again: already there, not copied twice.
    run(
        "profiles.import",
        json!({ "path": file.to_str().expect("utf-8") }),
    )
    .expect("again");
    assert!(ui.app.get_status_label().contains("1 already there"));
    assert!(
        run(
            "profiles.import",
            json!({ "path": adobe_file.to_str().expect("utf-8") }),
        )
        .is_err(),
        "Adobe's own are refused"
    );
    let listed = store(&ui);
    assert_eq!(listed["profiles"][0]["name"], "Synthetic Film", "{listed}");
    assert_eq!(listed["profiles"][0]["camera"], "Nikon Z 6");
    assert_eq!(listed["adobe_folders"], false);

    // Removing asks first and says what was checked.
    run(
        "profiles.remove",
        json!({ "camera": "Nikon Z 6", "name": "Synthetic Film" }),
    )
    .expect("ask");
    let note = store(&ui)["confirm"]["note"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(note.contains("Other catalogs were not checked"), "{note}");
    run(
        "profiles.remove",
        json!({ "camera": "Nikon Z 6", "name": "Synthetic Film", "confirm": true }),
    )
    .expect("remove");
    assert!(!user.join("Profiles/Nikon Z 6").exists());
    assert_eq!(store(&ui)["profiles"].as_array().map(Vec::len), Some(0));
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn the_profile_section_explains_a_profile_that_is_not_here() {
    let workspace = std::env::temp_dir().join(format!("pwl368-note-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let set = |ui: &Harness, summary: &str, note: &str, calm: bool| {
        let state = ui.app.global::<ProfileState>();
        state.set_summary(summary.into());
        state.set_note(note.into());
        state.set_note_calm(calm);
        state.set_has_profile(true);
        state.set_missing(true);
    };
    let adobe = "Lightroom used Adobe Color; shown with PWL colour.";
    let absent = "Profile not installed: Synthetic Film. Shown with PWL colour until it is imported (Settings › Profiles).";

    // Collapsed, Adobe's own is named calmly and the description says the
    // app's colour stands in; one not installed is flagged as missing.
    set(&ui, "Adobe Color", adobe, true);
    ui.render();
    let heading = scroll_panel_to(&mut ui, "develop.profile.summary").to_json();
    assert_eq!(heading["label"], "Adobe Color", "{heading}");
    assert_eq!(heading["description"], adobe);
    set(&ui, "Synthetic Film", absent, false);
    ui.render();
    let heading = scroll_panel_to(&mut ui, "develop.profile.summary").to_json();
    assert_eq!(heading["label"], "Missing", "{heading}");
    assert_eq!(heading["description"], "Missing: Synthetic Film");

    // Open, the note under the menu says why, pointing at Settings ›
    // Profiles for one not installed.
    ui.editor
        .commands
        .execute(
            "develop.section",
            &serde_json::json!({ "section": "profile" }),
        )
        .expect("open");
    ui.render();
    let body = scroll_panel_to(&mut ui, "develop.profile.missing").to_json();
    assert_eq!(body["label"], absent, "{body}");
    set(&ui, "Adobe Color", adobe, true);
    ui.render();
    let body = scroll_panel_to(&mut ui, "develop.profile.missing").to_json();
    assert_eq!(body["label"], adobe, "{body}");
    let _ = std::fs::remove_dir_all(&workspace);
}
