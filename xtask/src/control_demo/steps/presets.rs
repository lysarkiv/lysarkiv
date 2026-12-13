use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    presets(client, &demo.dir.join("presets"))
}

/// LUTs (#81): a generated channel swap is imported into the catalog's
/// library and applied as one step that re-runs only the final pass; the
/// export is the swap of the plain export (within JPEG tolerance),
/// strength 0 is the plain export's bytes, 50 % and the F-Log2 input change
/// it, and undo returns to no LUT.
/// Presets (#188): save the photo's look as a preset, see it in the
/// Develop panel's Presets section, preview it (by the keys' command and
/// by resting the pointer on it) without recording anything, apply it,
/// take its Amount to 50 % (which fades its red point curve half way,
/// #256), open the Save dialog, and undo. `root` is the
/// app's `--presets-root`, never the user's folder.
fn presets(client: &mut Client, root: &Path) -> Result<(), Box<dyn Error>> {
    const NAME: &str = "Demo Look";
    client.execute(
        "develop.section",
        json!({ "section": "presets", "expanded": true }),
    )?;
    client.execute(
        "develop.set",
        json!({ "light.contrast": 30, "color.vibrance": 25 }),
    )?;
    // A red point curve, which the Amount fades (#256).
    client.execute(
        "develop.tone_curve.points",
        json!({ "channel": "red", "points": "0:0,64:32,192:224,255:255" }),
    )?;
    client.execute("develop.preset.save", json!({ "name": NAME }))?;
    check(
        root.join("Presets/My Looks/Demo Look.json").is_file(),
        "the preset is written to the presets folder",
    )?;
    client.execute(
        "develop.set",
        json!({ "light.contrast": 0, "color.vibrance": 0 }),
    )?;
    client.execute(
        "develop.tone_curve.points",
        json!({ "channel": "red", "points": "off" }),
    )?;
    let saved = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let panel = &saved["inspect"]["presets"]["panel"];
    eprintln!("presets: {}", panel["rows"]);
    check(
        panel["expanded"] == true
            && panel["rows"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["name"] == NAME
                        && row["kind"] == "preset"
                        && row["summary"]
                            .as_str()
                            .is_some_and(|summary| summary.contains("Tone"))
                })
            }),
        "the section lists the preset",
    )?;
    let undo = saved["inspect"]["history"]["undo"].clone();
    client.screenshot("03-presets-section")?;
    client.check_labelled("the Presets section")?;

    // The keys' preview: L, then a highlight, records nothing.
    client.execute("develop.preset.focus", json!({}))?;
    client.execute("develop.preset.highlight", json!({ "name": NAME }))?;
    let previewed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        previewed["inspect"]["presets"]["panel"]["previewing"]["name"] == NAME
            && previewed["inspect"]["history"]["undo"] == undo,
        "a highlighted preset previews without a step",
    )?;
    client.execute("develop.preset.preview", json!({}))?;

    // Resting the pointer on its row previews it too.
    let rows = previewed["inspect"]["presets"]["panel"]["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let index = rows
        .iter()
        .position(|row| row["name"] == NAME)
        .ok_or("no Demo Look row")?;
    client.call("ui.hover", json!({ "id": format!("preset.row.{index}") }))?;
    // The row's own delay is short; wait for the preview, not for a time.
    let deadline = Instant::now() + Duration::from_secs(10);
    while client.call("ui.inspect", json!({}))?["presets"]["panel"]["previewing"]["name"] != NAME {
        check(
            Instant::now() < deadline,
            "resting on a preset previews it within 10 s",
        )?;
        std::thread::sleep(Duration::from_millis(50));
    }
    let hovered = client.screenshot("03-presets-hover")?;
    check(
        hovered["inspect"]["presets"]["panel"]["previewing"]["name"] == NAME
            && hovered["inspect"]["history"]["undo"] == undo,
        "resting on a preset previews it without a step",
    )?;
    // Leaving the list ends the pointer's preview as the pointer moves,
    // with no timer to wait for, even though the keys' highlight is still
    // on the same preset.
    client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
    let left = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        left["inspect"]["presets"]["panel"]["previewing"].is_null(),
        "leaving the list ends the preview",
    )?;

    // Apply, then the Amount amends the same step.
    client.execute("develop.preset.apply", json!({ "name": NAME }))?;
    client.execute("develop.preset.amount", json!({ "amount": 50 }))?;
    let amount = client.screenshot("03-presets-amount")?;
    let inspect = &amount["inspect"];
    check(
        inspect["presets"]["panel"]["amount"].as_f64() == Some(50.0)
            && inspect["history"]["undo"]
                .as_str()
                .is_some_and(|undo| undo.contains(NAME) && undo.contains("50 %")),
        &format!(
            "the Amount amends the applied step ({})",
            inspect["history"]["undo"]
        ),
    )?;
    // Half way, the red curve is half way between the straight line and
    // the preset's, at both ends' points; nothing switches fully.
    eprintln!(
        "presets: red curve at 50 % {}",
        inspect["tone_curve"]["points"]["red"]
    );
    check(
        inspect["tone_curve"]["points"]["red"]
            == json!([[0.0, 0.0], [64.0, 48.0], [192.0, 208.0], [255.0, 255.0]])
            && inspect["presets"]["panel"]["amount_note"] == "",
        &format!(
            "the Amount fades the point curve ({}, note {})",
            inspect["tone_curve"]["points"]["red"], inspect["presets"]["panel"]["amount_note"]
        ),
    )?;

    // The Save dialog, labelled; Cancel closes it.
    client.execute("develop.preset.new", json!({}))?;
    let dialog = client.screenshot("03-presets-save-dialog")?;
    check(
        dialog["inspect"]["presets"]["panel"]["dialog"]["kind"] == "save",
        "Save Current Settings as Preset… opens the dialog",
    )?;
    client.check_labelled("the Save Preset dialog")?;
    client.call("ui.click", json!({ "id": "preset.dialog.cancel" }))?;
    let closed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        closed["inspect"]["presets"]["panel"]["dialog"].is_null(),
        "Cancel closes the dialog",
    )?;
    client.execute("edit.undo", json!({}))?;
    Ok(())
}
