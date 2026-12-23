use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    looks(client, &demo.dir.join("looks"))
}

/// A develop template that names a camera profile.
fn template(title: &str, profile: &str) -> String {
    format!(
        "s = {{ title = \"{title}\", type = \"Develop\", value = {{ settings = {{ \
         CameraProfile = \"{profile}\", Exposure2012 = 0.15 }} }} }}"
    )
}

/// Bringing looks over from Lightroom and Camera Raw (#368), all on
/// synthetic files in this step's own folder (never the machine's Adobe or
/// VSCO folders): Import from Lightroom / Camera Raw… reviews a made-up
/// backup and copies its profile, presets and local adjustment preset (as a
/// mask preset, #417), the Profile section explains
/// each kind of profile that is not here, and the LUTs panel previews and
/// applies a LUT. Everything imported is removed again.
fn looks(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const GROUP: &str = "Demo Looks";
    let _ = fs::remove_dir_all(dir);
    let backup = dir.join("Backup");
    let write = |path: PathBuf, bytes: &[u8]| -> Result<(), Box<dyn Error>> {
        fs::create_dir_all(path.parent().ok_or("no parent")?)?;
        fs::write(path, bytes)?;
        Ok(())
    };
    // A profile for a camera the demo has no photo of.
    write(
        backup.join("CameraProfiles/Synthetic Film.dcp"),
        &camera_profiles::write(&camera_profiles::synthetic_parts(
            "Synthetic Film",
            "Canon EOS R5",
            1.0,
        )),
    )?;
    for (file, title, profile) in [
        ("Adobe.lrtemplate", "Demo Adobe Color", "Adobe Color"),
        ("Other.lrtemplate", "Demo Other Camera", "Synthetic Film"),
        ("Absent.lrtemplate", "Demo Not Installed", "Synthetic Absent"),
    ] {
        write(
            backup.join("Develop Presets").join(GROUP).join(file),
            template(title, profile).as_bytes(),
        )?;
    }
    write(
        backup.join("Local Adjustment Presets/Dodge.lrtemplate"),
        b"s = { title = \"Dodge\", type = \"LocalizedAdjustmentPreset\", value = { settings = { Exposure = 0.3 } } }",
    )?;
    write(backup.join("readme.txt"), b"not a look")?;

    let source = backup.to_str().ok_or("the backup path is not UTF-8")?;
    client.execute("migrate.open", json!({ "path": source }))?;
    let review = client.screenshot("03-looks-review")?;
    let state = &review["inspect"]["migrate"];
    eprintln!("looks: {}", state["kinds"]);
    let kind = |id: &str| {
        state["kinds"]
            .as_array()
            .and_then(|kinds| kinds.iter().find(|kind| kind["id"] == id))
            .cloned()
            .unwrap_or(Value::Null)
    };
    check(
        kind("profiles")["new"] == 1
            && kind("presets")["new"] == 2
            && kind("presets")["reason"] == "1 skipped by profile choice"
            && kind("local_adjustments")["new"] == 1
            && kind("other")["found"] == 1,
        "the review sorts the backup by kind",
    )?;
    let choices: Vec<_> = state["profiles"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| (row["problem"].clone(), row["choice"].clone()))
                .collect()
        })
        .unwrap_or_default();
    check(
        choices
            == [
                (json!("adobe"), json!("without")),
                (json!("uncovered"), json!("skip")),
                (json!("missing"), json!("without")),
            ],
        "the review's Profiles section offers the defaults (#436)",
    )?;
    client.check_labelled("the Lightroom / Camera Raw review")?;
    // Keep every reference, so the Profile section below can show each note.
    for problem in ["adobe", "uncovered", "missing"] {
        client.execute(
            "migrate.profile_choice",
            json!({ "problem": problem, "choice": "keep" }),
        )?;
    }
    let kept = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        kept["inspect"]["migrate"]["to_import"] == 5,
        "keeping the references imports all three presets",
    )?;
    client.call("ui.click", json!({ "id": "migrate.import" }))?;
    let done = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        done["inspect"]["migrate"].is_null()
            && done["inspect"]["profiles_store"]["profiles"]
                .as_array()
                .is_some_and(|profiles| profiles.len() == 1),
        "the import copies the profile into the app's store",
    )?;
    let masks = &done["inspect"]["mask_presets"]["folders"];
    check(
        masks[0]["group"] == "Lightroom" && masks[0]["presets"][0]["name"] == "Dodge",
        "the local adjustment preset becomes a mask preset",
    )?;
    client.execute("migrate.open", json!({ "path": source }))?;
    let again = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        again["inspect"]["migrate"]["to_import"] == 0,
        "a second run imports nothing",
    )?;
    client.execute("migrate.close", json!({}))?;

    // Each kind of profile that is not here, on the open photo. Run alone
    // (`--only looks`), the app starts in the grid.
    if client.call("ui.inspect", json!({}))?["mode"] != "develop" {
        client.execute("library.open", json!({}))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    }
    client.execute(
        "develop.section",
        json!({ "section": "profile", "expanded": true }),
    )?;
    for (title, kind, shot) in [
        ("Demo Adobe Color", "adobe", "03-looks-note-adobe"),
        ("Demo Other Camera", "other_camera", "03-looks-note-other-camera"),
        ("Demo Not Installed", "not_installed", "03-looks-note-not-installed"),
    ] {
        client.execute(
            "develop.preset.apply",
            json!({ "name": title, "group": GROUP }),
        )?;
        show_panel_row(client, "develop.profile.missing")?;
        let shown = client.screenshot(shot)?;
        let note = &shown["inspect"]["profile"]["note"];
        eprintln!("looks: {title}: {note}");
        check(note["kind"] == kind, &format!("{title} shows the {kind} note"))?;
        client.execute("edit.undo", json!({}))?;
    }
    client.execute(
        "develop.section",
        json!({ "section": "profile", "expanded": false }),
    )?;

    // The LUTs panel: import, hover preview, apply.
    let film = dir.join("Film");
    fs::create_dir_all(&film)?;
    fs::write(film.join("Demo Swap.cube"), channel_swap_cube(9))?;
    client.execute(
        "develop.luts.import",
        json!({ "path": film.to_str().ok_or("the LUT path is not UTF-8")? }),
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "luts", "expanded": true }),
    )?;
    show_panel_row(client, "lut.row.1")?;
    client.execute(
        "develop.luts.preview",
        json!({ "name": "Demo Swap", "group": "Film" }),
    )?;
    let panel = client.screenshot("03-looks-luts-panel")?;
    check(
        panel["inspect"]["luts_panel"]["rows"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["name"] == "Demo Swap")),
        "the LUTs panel lists the LUT under its folder",
    )?;
    client.execute(
        "develop.luts.apply",
        json!({ "name": "Demo Swap", "group": "Film" }),
    )?;
    let applied = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        applied["inspect"]["lut"]["name"] == "Demo Swap",
        "a click applies the LUT",
    )?;
    client.execute("edit.undo", json!({}))?;

    // Leave nothing for later steps.
    client.execute(
        "develop.luts.delete",
        json!({ "name": "Demo Swap", "group": "Film", "confirm": true }),
    )?;
    for title in ["Demo Adobe Color", "Demo Other Camera", "Demo Not Installed"] {
        client.execute(
            "develop.preset.delete",
            json!({ "name": title, "group": GROUP }),
        )?;
    }
    client.execute(
        "develop.mask.preset.delete",
        json!({ "name": "Dodge", "group": "Lightroom" }),
    )?;
    client.execute(
        "profiles.remove",
        json!({ "camera": "Canon EOS R5", "name": "Synthetic Film", "confirm": true }),
    )?;
    let clean = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        clean["inspect"]["profiles_store"]["profiles"]
            .as_array()
            .is_some_and(Vec::is_empty)
            && clean["inspect"]["mask_presets"]["folders"]
                .as_array()
                .is_some_and(Vec::is_empty),
        "the demo leaves the stores as it found them",
    )?;
    Ok(())
}
