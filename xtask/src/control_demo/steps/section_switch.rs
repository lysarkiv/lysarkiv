use super::*;

const EXPOSURE: f64 = 1.0;

/// A Develop section turned off and on again (#383): Light, with a
/// brighter exposure, is switched off by its heading's switch. The heading
/// and sliders dim and keep their values; switching it on brings the
/// exposure back. Then the switches in both themes, with Colour off and
/// under the pointer on White Balance (#379). Ends with every section on
/// and the exposure as it was.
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

    // The switches' look (#379), in both themes: small and grey, shown on
    // a changed section (Light) and a switched-off one (Colour), and on
    // an unchanged one only under the pointer (White Balance).
    let colour_open = widget(client, "develop.section.color")?["expanded"] == true;
    client.execute(
        "develop.section",
        json!({ "section": "color", "expanded": true }),
    )?;
    show_panel_row(client, "develop.switch.color")?;
    client.call("ui.click", json!({ "id": "develop.switch.color" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    show_panel_row(client, "develop.switch.light")?;
    for theme in ["graphite", "warm"] {
        client.call("ui.theme", json!({ "name": theme, "accent": "theme" }))?;
        client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        client.screenshot(&format!("section-switch-{theme}"))?;
        client.call("ui.hover", json!({ "id": "develop.section.white_balance" }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        client.screenshot(&format!("section-switch-{theme}-hover"))?;
    }
    client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
    client.call("ui.theme", json!({ "name": "graphite", "accent": "theme" }))?;
    client.call("ui.click", json!({ "id": "develop.switch.color" }))?;
    check(
        widget(client, "develop.switch.color")?["checked"] == true,
        "the switch turns Colour back on",
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "color", "expanded": colour_open }),
    )?;

    client.execute("develop.set", json!({ "light.exposure": before }))?;
    client.execute(
        "develop.section",
        json!({ "section": "light", "expanded": was_open }),
    )?;
    Ok(())
}
