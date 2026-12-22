use super::*;

/// Favourite presets (#439): two presets added to the Favourites group at
/// the top of the Presets section, the second from its ⋯ menu.
pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    const GROUP: &str = "Demo Favourites";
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
    let names = ["Soft Matte", "Golden Hour", "Cool Fade"];
    for name in names {
        client.execute(
            "develop.preset.save",
            json!({"name": name, "group": GROUP, "groups": "exposure"}),
        )?;
    }
    client.execute(
        "develop.preset.favourite",
        json!({"name": "Soft Matte", "group": GROUP, "favourite": true}),
    )?;
    let rows = |client: &mut Client| -> Result<Vec<Value>, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["presets"]["panel"]["rows"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    };
    let index = rows(client)?
        .iter()
        .position(|row| row["name"] == "Golden Hour" && row["favourite"].is_null())
        .ok_or("no Golden Hour row")?;
    let menu = format!("preset.menu.{index}");
    show_panel_row(client, &menu)?;
    client.call("ui.click", json!({"id": menu}))?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    client.screenshot("develop-presets-favourite-menu")?;
    client.call("ui.click", json!({"id": format!("preset.favourite.{index}")}))?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    let shown = rows(client)?;
    check(
        shown.first().is_some_and(|row| row["name"] == "Favourites")
            && shown.get(1).is_some_and(|row| row["name"] == "Golden Hour")
            && shown.get(2).is_some_and(|row| row["name"] == "Soft Matte"),
        "the Favourites group lists both, by name, at the top",
    )?;
    show_panel_row(client, "preset.group.0")?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    client.screenshot("develop-presets-favourites")?;
    for name in names {
        client.execute("develop.preset.delete", json!({"name": name, "group": GROUP}))?;
    }
    Ok(())
}
