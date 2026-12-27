use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    preset_formats(
        client,
        &demo.dir.join("preset-formats"),
        &demo.dir.join("presets"),
    )
}

/// Import Presets… reads each file's format from its content (#255):
/// synthetic presets (never a real pack) in this step's own folder, one a
/// Lightroom template named .json, one a Lysarkiv preset, one JSON that is not
/// a preset. Reviewed, imported into this step's own group, undone. Then a
/// failure, which the problem banner shows until the next action works.
fn preset_formats(client: &mut Client, dir: &Path, root: &Path) -> Result<(), Box<dyn Error>> {
    const GROUP: &str = "Demo Preset Formats";
    const FIXTURES: [(&str, &str); 6] = [
        (
            "Synthetic Json Template.json",
            include_str!(
                "../../../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/Synthetic Json Template.json"
            ),
        ),
        (
            "Synthetic Returned.json",
            include_str!(
                "../../../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/Synthetic Returned.json"
            ),
        ),
        (
            "Synthetic Classic.lrtemplate",
            include_str!(
                "../../../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/Synthetic Classic.lrtemplate"
            ),
        ),
        (
            "Synthetic Camera Raw.xmp",
            include_str!(
                "../../../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/Synthetic Camera Raw.xmp"
            ),
        ),
        (
            "Synthetic Look.json",
            include_str!(
                "../../../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/Synthetic Look.json"
            ),
        ),
        (
            "notes.json",
            include_str!(
                "../../../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/notes.json"
            ),
        ),
    ];
    let _ = fs::remove_dir_all(dir);
    let pack = dir.join("Synthetic Mixed Pack");
    fs::create_dir_all(&pack)?;
    for (name, text) in FIXTURES {
        fs::write(pack.join(name), text)?;
    }
    let source = pack.to_str().ok_or("the preset folder is not UTF-8")?;
    client.execute("preset_import.open", json!({ "path": source }))?;
    let review = client.screenshot("03-preset-import-formats")?;
    let state = &review["inspect"]["presets"]["import"];
    let format_of = |file: &str| {
        state["items"].as_array().and_then(|items| {
            items
                .iter()
                .find(|item| item["file"] == file)
                .map(|item| item["format"].clone())
        })
    };
    eprintln!("preset formats: {} to import", state["to_import"]);
    check(
        format_of("Synthetic Json Template.json") == Some(json!("lrtemplate"))
            && format_of("Synthetic Returned.json") == Some(json!("lrtemplate"))
            && format_of("Synthetic Camera Raw.xmp") == Some(json!("XMP"))
            && format_of("Synthetic Look.json") == Some(json!("Lysarkiv"))
            && format_of("notes.json") == Some(json!("unknown"))
            && state["to_import"] == 5,
        "each file's format is read from its content, whatever its extension",
    )?;
    check(
        state["rows"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["kind"] == "preset" && row["value"] == "lrtemplate")
        }),
        "the review shows each preset's format",
    )?;
    client.check_labelled("the preset import review of mixed formats")?;
    client.execute("preset_import.group", json!({ "group": GROUP }))?;
    client.call("ui.click", json!({ "id": "preset_import.import" }))?;
    let group = root.join("Presets").join(GROUP);
    let imported = [
        group.join("Synthetic Json Template.json"),
        group.join("Synthetic Look.json"),
    ];
    let done = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        done["inspect"]["presets"]["import"].is_null()
            && imported.iter().all(|path| path.is_file()),
        "Import writes the template named .json and the Lysarkiv preset",
    )?;
    client.execute("library.undo", json!({}))?;
    check(
        imported.iter().all(|path| !path.exists()),
        "undo removes them",
    )?;

    // A failure is seen: the problem banner, until the next action works.
    let notes = pack.join("notes.json");
    check(
        client
            .execute(
                "develop.preset.import",
                json!({ "path": notes.to_str().ok_or("not UTF-8")? }),
            )
            .is_err(),
        "JSON that is not a preset cannot be imported",
    )?;
    let banner = client.screenshot("03-problem-banner")?;
    check(
        banner["inspect"]["problem"]
            .as_str()
            .is_some_and(|problem| problem.contains("notes.json")),
        &format!(
            "the problem banner says why ({})",
            banner["inspect"]["problem"]
        ),
    )?;
    client.check_labelled("the problem banner")?;
    client.execute("develop.preset.list", json!({}))?;
    let cleared = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        cleared["inspect"]["problem"].is_null(),
        "the next preset action that works puts the banner away",
    )?;
    Ok(())
}
