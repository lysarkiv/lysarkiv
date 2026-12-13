use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    preset_import(
        client,
        &demo.dir.join("preset-import"),
        &demo.dir.join("presets"),
    )
}

/// Import Presets… (#175): synthetic Lightroom and Camera Raw
/// presets (written by hand for the tests, never a real pack) in this
/// step's own folder, reviewed as a dry run, imported into this step's own
/// group of the app's `--presets-root`, then undone and redone as one
/// Library step and undone again, so no other step sees them.
fn preset_import(client: &mut Client, dir: &Path, root: &Path) -> Result<(), Box<dyn Error>> {
    const GROUP: &str = "Demo Lightroom Import";
    const FIXTURES: [(&str, &str); 4] = [
        (
            "Synthetic Pack/Synthetic Film.lrtemplate",
            include_str!(
                "../../../../crates/preset-import/tests/fixtures/Synthetic Pack/Synthetic Film.lrtemplate"
            ),
        ),
        (
            "Synthetic Pack/Synthetic Fade.lrtemplate",
            include_str!(
                "../../../../crates/preset-import/tests/fixtures/Synthetic Pack/Synthetic Fade.lrtemplate"
            ),
        ),
        (
            "Synthetic Pack/Synthetic Haze.lrtemplate",
            include_str!(
                "../../../../crates/preset-import/tests/fixtures/Synthetic Pack/Synthetic Haze.lrtemplate"
            ),
        ),
        (
            "xmp/Synthetic Film.xmp",
            include_str!("../../../../crates/preset-import/tests/fixtures/xmp/Synthetic Film.xmp"),
        ),
    ];
    let _ = fs::remove_dir_all(dir);
    for (name, text) in FIXTURES {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().ok_or("no parent")?)?;
        fs::write(path, text)?;
    }
    let source = dir.to_str().ok_or("the preset folder is not UTF-8")?;
    client.execute("preset_import.open", json!({ "path": source }))?;
    // A pack open with its presets, and a preset with its fields.
    client.execute("preset_import.toggle", json!({ "row": 0 }))?;
    client.execute("preset_import.toggle", json!({ "row": 2 }))?;
    let review = client.screenshot("03-preset-import-review")?;
    let state = &review["inspect"]["presets"]["import"];
    eprintln!(
        "preset import: {} to import, missing tools {}",
        state["to_import"], state["missing_tools"]
    );
    check(
        state["to_import"] == 3
            && state["rows"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["kind"] == "field" && row["label"] == "ToneCurvePV2012Red")
            }),
        "the review lists the presets and the open preset's fields",
    )?;
    client.check_labelled("the preset import review")?;
    client.execute("preset_import.group", json!({ "group": GROUP }))?;
    let grouped = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        grouped["inspect"]["presets"]["import"]["groups"] == json!([GROUP]),
        "the review imports into the typed group",
    )?;
    client.call("ui.click", json!({ "id": "preset_import.import" }))?;
    let group = root.join("Presets").join(GROUP);
    let imported = [
        group.join("Synthetic Film.json"),
        group.join("Synthetic Fade.json"),
    ];
    let done = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        done["inspect"]["presets"]["import"].is_null()
            && imported.iter().all(|path| path.is_file())
            && !group.join("Synthetic Haze.json").exists(),
        "Import writes the presets that set something PWL has",
    )?;
    client.execute("library.undo", json!({}))?;
    check(
        imported.iter().all(|path| !path.exists()),
        "undo removes the imported presets",
    )?;
    client.execute("library.redo", json!({}))?;
    check(
        imported.iter().all(|path| path.is_file()),
        "redo writes them again",
    )?;
    client.execute("library.undo", json!({}))?;
    Ok(())
}
