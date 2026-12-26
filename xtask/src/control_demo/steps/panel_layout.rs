use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    panel_layout(client)
}

/// The Develop panel's own layout (#382): Light, held and dragged above
/// Presets, goes first (a line shows where mid-drag); hidden Effects with
/// a changed vignette leaves a note; Reset Panel Layout puts it all back.
/// Ends with the default layout and the vignette at 0.
fn panel_layout(client: &mut Client) -> Result<(), Box<dyn Error>> {
    // Run alone (`--only panel-layout`), the app starts in the grid.
    if client.call("ui.inspect", json!({}))?["mode"] != "develop" {
        client.execute("library.open", json!({}))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    }
    let sections = |client: &mut Client| -> Result<Vec<String>, Box<dyn Error>> {
        let inspect = client.call("ui.inspect", json!({}))?;
        Ok(inspect["layout"]["panel"]["sections"]
            .as_array()
            .ok_or("ui.inspect has no layout.panel.sections")?
            .iter()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect())
    };
    let defaults = sections(client)?;
    check(
        defaults.first().map(String::as_str) == Some("presets")
            && defaults
                .iter()
                .rev()
                .take(3)
                .map(String::as_str)
                .eq(["film", "profile", "calibration"]),
        &format!("the panel starts in its default order: {defaults:?}"),
    )?;
    show_panel_row(client, "develop.section.presets")?;
    let top = |widget: &Value| widget["rect"]["y"].as_f64().unwrap_or(f64::NAN);
    let presets = top(&widget(client, "develop.section.presets")?);
    let light = top(&widget(client, "develop.section.light")?);
    let dy = presets - light - 4.0;

    // Held, then dragged: the line shows where Light will land.
    client.call(
        "ui.drag",
        json!({ "id": "develop.section.light", "dx": 0, "dy": dy, "hold_ms": 600, "release": false }),
    )?;
    client.screenshot("develop-panel-layout-dragging")?;
    client.call(
        "ui.release",
        json!({ "id": "develop.section.light", "dy": dy }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let moved = sections(client)?;
    check(
        moved.first().map(String::as_str) == Some("light") && moved.len() == defaults.len(),
        &format!("Light moves first: {moved:?}"),
    )?;
    client.screenshot("develop-panel-layout-moved")?;

    // Hidden, Effects still applies its vignette, and a note says so.
    client.execute("develop.set", json!({ "effects.vignette": -40.0 }))?;
    client.execute(
        "develop.panel.show",
        json!({ "section": "effects", "shown": false }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        !sections(client)?.contains(&"effects".to_owned()),
        "Effects is hidden",
    )?;
    let note = widget(client, "develop.panel.hidden_changes")?;
    check(
        note.to_string().contains("Effects"),
        &format!("the note names Effects: {note}"),
    )?;
    client.screenshot("develop-panel-layout-hidden")?;

    client.execute("develop.panel.reset", json!({}))?;
    client.execute(
        "develop.panel.show",
        json!({ "section": "histogram", "shown": false }),
    )?;
    let hidden = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let counts = |result: &Value| {
        result["inspect"]["render"]["stage_runs"]["histogram"]
            .as_u64()
            .ok_or("ui.inspect has no histogram run count")
    };
    client.execute("develop.set", json!({ "effects.vignette": 0.0 }))?;
    let shot = client.screenshot("develop-panel-histogram-hidden")?;
    check(shot["inspect"]["histogram"].is_null(), "no histogram is shown")?;
    check(
        counts(&shot)? == counts(&hidden)?,
        "editing with the histogram hidden does not count it",
    )?;
    client.execute("develop.panel.reset", json!({}))?;
    let reset = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        counts(&reset)? > counts(&shot)? && !reset["inspect"]["histogram"].is_null(),
        "reset shows and counts the histogram again",
    )?;
    check(sections(client)? == defaults, "the layout is reset")?;
    client.screenshot("develop-panel-layout-reset")?;
    eprintln!("panel layout: moved, hidden with a note, histogram hidden, reset");
    Ok(())
}
