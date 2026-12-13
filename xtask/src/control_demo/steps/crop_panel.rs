use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    crop_panel(client)
}

/// The crop tool's side panel (#177): Crop & Straighten replaces the
/// Develop panel while the tool is open, the photo keeps its viewport,
/// the aspect list opens over the panel and picks by a click, `crop.lock`
/// and `crop.overlay` change what the panel shows, and Cancel brings the
/// Develop panel back with nothing recorded.
fn crop_panel(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let ids = |client: &mut Client| -> Result<Vec<String>, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({}))?;
        Ok(found["widgets"]
            .as_array()
            .ok_or("no widgets")?
            .iter()
            .filter_map(|widget| widget["id"].as_str().map(str::to_owned))
            .collect())
    };
    let viewport = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": "develop.viewport" }))?;
        Ok(found["widgets"][0]["rect"].clone())
    };
    let before =
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"].clone();
    let photo_area = viewport(client)?;
    client.execute("crop.toggle", json!({}))?;
    let shown = ids(client)?;
    for id in [
        "crop.reset_geometry",
        "crop.aspect",
        "crop.lock",
        "slider.crop.straighten",
        "crop.overlay",
        "crop.section.transform",
        "slider.geometry.perspective_vertical",
        "crop.section.lens",
        "slider.geometry.distortion",
        "crop.cancel",
        "crop.done",
    ] {
        check(
            shown.iter().any(|shown| shown == id),
            &format!("the crop panel shows {id}"),
        )?;
    }
    check(
        !shown.iter().any(|id| id == "slider.light.exposure"),
        "the tone sections are hidden while cropping",
    )?;
    check(
        viewport(client)? == photo_area,
        "nothing sits under the photo: its viewport is as in Develop",
    )?;

    client.call("ui.click", json!({ "id": "crop.aspect" }))?;
    let listed = client.screenshot("03-crop-panel-aspect")?;
    check(
        ids(client)?.iter().any(|id| id == "crop.aspect.as_shot"),
        "the aspect list opens with As Shot",
    )?;
    client.check_labelled("the aspect list")?;
    client.call("ui.click", json!({ "id": "crop.aspect.4:5" }))?;
    client.execute("crop.overlay", json!({ "overlay": "grid" }))?;
    let shot = client.screenshot("03-crop-panel")?;
    let crop = &shot["inspect"]["crop"];
    check(
        crop["preset"] == "4:5" && crop["locked"] == true && crop["overlay"] == "grid",
        &format!("a click picks 4:5, locked, under a grid: {crop}"),
    )?;
    check(
        listed["inspect"]["history"] == before["history"],
        "opening the list records nothing",
    )?;
    client.execute("crop.lock", json!({ "locked": false }))?;
    let unlocked = client.call("ui.inspect", json!({}))?["crop"].clone();
    check(
        unlocked["locked"] == false && unlocked["preset"] == "Free",
        "crop.lock frees the ratio",
    )?;
    client.execute("crop.overlay", json!({ "overlay": "thirds" }))?;

    // Hover hints and the rotate zone (#186).
    let widget = |client: &mut Client, id: &str| -> Result<Value, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        Ok(found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id))
            .cloned()
            .unwrap_or(Value::Null))
    };
    client.call("ui.hover", json!({ "id": "crop.flip" }))?;
    check(
        widget(client, "ui.hint")?.is_null(),
        "a hint waits a moment before it shows",
    )?;
    // The hint's own delay is short; wait for it to show, not for a time.
    let deadline = Instant::now() + Duration::from_secs(10);
    while widget(client, "ui.hint")?.is_null() {
        check(
            Instant::now() < deadline,
            "hovering Flip shows a hint within 10 s",
        )?;
        std::thread::sleep(Duration::from_millis(50));
    }
    client.screenshot("03-crop-hint-flip")?;
    let hint = widget(client, "ui.hint")?;
    check(
        hint["label"]
            .as_str()
            .is_some_and(|label| label.starts_with("Flip Horizontal")),
        &format!("hovering Flip names it: {hint}"),
    )?;
    let scale =
        number(&client.call("ui.inspect", json!({}))?["window"]["scale_factor"]).unwrap_or(1.0);
    let area = viewport(client)?;
    let rect = client.call("ui.inspect", json!({}))?["crop"]["rect"].clone();
    let (Some(width), Some(height), Some(right), Some(top)) = (
        number(&area["width"]),
        number(&area["height"]),
        number(&rect[2]),
        number(&rect[1]),
    ) else {
        return Err(format!("no crop rect in {area} {rect}").into());
    };
    // Diagonally past the top-right handle, in the band the fit keeps free.
    const PAST_CORNER: f64 = 14.0;
    client.call(
        "ui.hover",
        json!({
            "id": "develop.viewport",
            "x": (right / scale + PAST_CORNER) / width,
            "y": (top / scale - PAST_CORNER) / height,
        }),
    )?;
    let corner = client.screenshot("03-crop-rotate-corner")?;
    check(
        corner["inspect"]["crop"]["cursor"] == "rotate"
            && !widget(client, "crop.rotate_cursor")?.is_null()
            && widget(client, "ui.hint")?.is_null(),
        &format!(
            "past a corner the pointer turns into the rotate glyph: {}",
            corner["inspect"]["crop"]
        ),
    )?;
    client.execute("crop.cancel", json!({}))?;
    let after =
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"].clone();
    check(
        after["crop"].is_null()
            && after["history"] == before["history"]
            && after["framing"] == before["framing"],
        "Cancel leaves no step",
    )?;
    check(
        ids(client)?.iter().any(|id| id == "slider.light.exposure"),
        "the Develop panel is back",
    )
}
