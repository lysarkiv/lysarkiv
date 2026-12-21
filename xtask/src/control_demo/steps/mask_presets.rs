use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    mask_presets(client)
}

/// Mask presets (#417): the selected mask's edits saved under a name show
/// in the Masks panel's preset list, a click on one applies its edits to
/// another mask as one undo step, and a rename and a delete change the
/// app-wide store. Cancel then undoes the masks; the preset is deleted.
fn mask_presets(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const NAME: &str = "Demo Dodge";
    // Run alone (`--only mask-presets`), the app starts in the grid.
    if client.call("ui.inspect", json!({}))?["mode"] != "develop" {
        client.execute("library.open", json!({}))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    }
    client.execute("develop.mask.toggle", json!({}))?;
    client.execute("develop.mask.add", json!({ "kind": "radial" }))?;
    client.execute(
        "develop.mask.set",
        json!({ "exposure": 0.6, "shadows": 30, "clarity": -20 }),
    )?;
    client.execute("develop.mask.preset.save", json!({ "name": NAME }))?;
    client.execute("develop.mask.add", json!({ "kind": "linear" }))?;
    let before = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let rows = client.call("ui.widgets", json!({ "contains": "mask.preset." }))?;
    let row = rows["widgets"]
        .as_array()
        .and_then(|widgets| {
            widgets
                .iter()
                .find(|widget| widget["label"].as_str() == Some(NAME))
        })
        .and_then(|widget| widget["id"].as_str().map(str::to_owned))
        .ok_or("the saved preset is listed in the Masks panel")?;
    client.call("ui.click", json!({ "id": row }))?;
    let applied = client.screenshot("03-mask-presets")?;
    let masks = applied["inspect"]["masks"].as_array().cloned().unwrap_or_default();
    eprintln!("mask presets: {}", applied["inspect"]["mask_presets"]);
    check(
        masks.len() == 2 && number(&masks[1]["edits"]["exposure"]).is_some_and(|ev| (ev - 0.6).abs() < 1e-4),
        "a click on the preset applies its edits to the selected mask",
    )?;
    check(
        applied["inspect"]["history"]["undo"] == format!("Undo Apply Mask Preset ‘{NAME}’"),
        &format!("applying it is one step ({})", applied["inspect"]["history"]["undo"]),
    )?;
    check(
        before["inspect"]["history"]["undo"] != applied["inspect"]["history"]["undo"],
        "the apply is a new step",
    )?;
    client.check_labelled("the mask preset list")?;

    client.execute(
        "develop.mask.preset.rename",
        json!({ "name": NAME, "to": "Demo Lift" }),
    )?;
    client.execute("develop.mask.preset.delete", json!({ "name": "Demo Lift" }))?;
    client.execute("develop.mask.cancel", json!({}))?;
    let clean = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        clean["inspect"]["mask_presets"]["folders"]
            .as_array()
            .is_some_and(Vec::is_empty)
            && clean["inspect"]["masks"]
                .as_array()
                .is_none_or(Vec::is_empty),
        "the demo leaves no preset and no mask behind",
    )?;
    Ok(())
}
