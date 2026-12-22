use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    if client.call("ui.inspect", json!({}))?["mode"] != "develop" {
        client.execute("view.develop", json!({}))?;
        client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    }
    client.execute(
        "develop.section",
        json!({"section": "presets", "expanded": true}),
    )?;
    client.execute("develop.preset.filter", json!({"text": ""}))?;
    let names: Vec<String> = (1..=24).map(|index| format!("Look {index:02}")).collect();
    for name in &names {
        client.execute(
            "develop.preset.save",
            json!({"name": name, "group": "Demo Looks"}),
        )?;
    }
    show_panel_row(client, "preset.resize")?;
    let before = widget(client, "preset.list")?;
    client.call("ui.drag", json!({"id": "preset.resize", "dx": 0, "dy": -88}))?;
    let after = widget(client, "preset.list")?;
    check(
        after["rect"]["height"].as_f64().unwrap_or_default()
            < before["rect"]["height"].as_f64().unwrap_or_default(),
        "dragging the Presets splitter shortens the list",
    )?;
    client.call("ui.scroll", json!({"id": "preset.list", "dx": 0, "dy": -155}))?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    client.screenshot("develop-presets-resized-and-scrolled")?;
    client.execute("develop.panel.reset", json!({}))?;
    for name in &names {
        client.execute(
            "develop.preset.delete",
            json!({"name": name, "group": "Demo Looks"}),
        )?;
    }
    Ok(())
}
