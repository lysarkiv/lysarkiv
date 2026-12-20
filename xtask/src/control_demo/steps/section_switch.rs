use super::*;

const EXPOSURE: f64 = 1.0;

/// A Develop section turned off and on again (#383): Light, with a
/// brighter exposure, is switched off by its heading's switch. The heading
/// and sliders dim and keep their values; switching it on brings the
/// exposure back. Ends with Light on and the exposure as it was.
pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    // Run alone (`--only section-switch`), the app starts in the grid.
    if client.call("ui.inspect", json!({}))?["mode"] != "develop" {
        client.execute("library.open", json!({}))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    }
    let before = client.call("ui.inspect", json!({}))?["controls"]["light.exposure"].clone();
    let was_open = widget(client, "develop.section.light")?["expanded"] == true;
    client.execute(
        "develop.section",
        json!({ "section": "light", "expanded": true }),
    )?;
    client.execute("develop.set", json!({ "light.exposure": EXPOSURE }))?;
    show_panel_row(client, "develop.switch.light")?;
    check(
        widget(client, "develop.switch.light")?["checked"] == true,
        "Light starts on",
    )?;

    client.call("ui.click", json!({ "id": "develop.switch.light" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
    let switch = widget(client, "develop.switch.light")?;
    let inspect = client.call("ui.inspect", json!({}))?;
    check(
        switch["checked"] == false && switch["label"] == "Turn on Light",
        &format!("the switch turns Light off: {switch}"),
    )?;
    check(
        inspect["controls"]["light.exposure"].as_f64() == Some(EXPOSURE),
        "Light keeps its exposure while off",
    )?;
    client.screenshot("develop-section-switch-off")?;

    client.call("ui.click", json!({ "id": "develop.switch.light" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
    check(
        widget(client, "develop.switch.light")?["checked"] == true,
        "the switch turns Light back on",
    )?;
    client.screenshot("develop-section-switch-on")?;

    client.execute("develop.set", json!({ "light.exposure": before }))?;
    client.execute(
        "develop.section",
        json!({ "section": "light", "expanded": was_open }),
    )?;
    Ok(())
}
