use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    if client.call("ui.inspect", json!({}))?["mode"] != "develop" {
        client.execute("view.develop", json!({}))?;
        client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    }
    settings_accent(client)
}

/// Settings ▸ Appearance ▸ Accent (#94), in Graphite: a click on the Lime
/// swatch restyles Settings and the app live (`settings-accent.png`) and
/// is saved; the Library (`settings-accent-library.png`) and Develop
/// (`settings-accent-develop.png`) show it, while Develop's surround stays
/// Graphite's neutral grey. A custom colour too dark to read is refused
/// with a note, and a light one is taken (`settings-accent-custom.png`).
/// Ends back on the theme's accent in Develop, with Settings closed.
fn settings_accent(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const LIME: &str = "#d5ff58";
    const SURROUND: &str = "#1c1c1c";
    client.execute("appearance.theme", json!({"name": "graphite"}))?;
    client.execute("app.settings", json!({}))?;
    client.call(
        "ui.click",
        json!({ "id": "settings.accent.lime", "window": "settings" }),
    )?;
    let shot = client.call(
        "ui.screenshot",
        json!({ "name": "settings-accent", "window": "settings" }),
    )?;
    let inspect = &shot["inspect"];
    check(
        inspect["settings"]["accent"] == "lime"
            && inspect["appearance"]["accent"] == "lime"
            && inspect["appearance"]["accent_color"] == LIME,
        &format!(
            "a click on Lime restyles Settings and the app live: {} {}",
            inspect["settings"], inspect["appearance"]
        ),
    )?;

    let dark = client.call("ui.theme", json!({ "accent": "#202020" }));
    check(
        dark.as_ref().is_err_and(|error| error.to_string().contains("too dark")),
        &format!("a custom accent too dark to read is refused: {dark:?}"),
    )?;
    let custom = client.call("ui.theme", json!({ "accent": "#ffc0a0" }))?;
    check(
        custom["accent"] == "#ffc0a0" && custom["accent_color"] == "#ffc0a0",
        &format!("a light custom accent is taken: {custom}"),
    )?;
    client.call(
        "ui.screenshot",
        json!({ "name": "settings-accent-custom", "window": "settings" }),
    )?;
    client.call("ui.theme", json!({ "accent": "lime" }))?;
    client.execute("app.settings", json!({"shown": false}))?;

    client.execute("view.grid", json!({}))?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    let library = client.screenshot("settings-accent-library")?;
    check(
        library["inspect"]["mode"] == "library"
            && library["inspect"]["appearance"]["accent_color"] == LIME,
        "the Library shows the Lime accent",
    )?;
    client.execute("view.develop", json!({}))?;
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    let develop = client.screenshot("settings-accent-develop")?;
    check(
        develop["inspect"]["mode"] == "develop"
            && develop["inspect"]["appearance"]["accent_color"] == LIME
            && develop["inspect"]["appearance"]["surround"] == SURROUND
            && develop["inspect"]["appearance"]["renderer_surround"] == SURROUND,
        &format!(
            "Develop shows the Lime accent around a neutral surround: {}",
            develop["inspect"]["appearance"]
        ),
    )?;
    let back = client.call("ui.theme", json!({ "accent": "theme" }))?;
    check(
        back["accent"] == "theme" && back["accent_color"] == "#8fb4ff",
        &format!("ui.theme's accent returns to Graphite's own: {back}"),
    )?;
    eprintln!("settings: accent lime (settings, library, develop), custom, neutral surround, theme");
    Ok(())
}
