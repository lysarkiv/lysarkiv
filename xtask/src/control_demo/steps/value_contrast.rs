use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    if demo.only {
        client.execute("library.select", json!({ "index": 0 }))?;
        client.execute("library.open", json!({}))?;
        client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
        client.execute(
            "develop.set",
            json!({ "light.exposure": EXPOSURE, "light.contrast": CONTRAST }),
        )?;
    }

    for theme in ["graphite", "warm"] {
        client.call("ui.theme", json!({ "name": theme, "accent": "theme" }))?;
        client.execute("view.grid", json!({}))?;
        client.screenshot(&format!("value-contrast-{theme}-library"))?;
        client.execute("view.develop", json!({}))?;
        client.screenshot(&format!("value-contrast-{theme}-develop"))?;
        client.execute("export.open", json!({}))?;
        client.screenshot(&format!("value-contrast-{theme}-dialog"))?;
        client.call("ui.click", json!({ "id": "export.close" }))?;

        let custom = "#ffc0a0";
        client.call("ui.theme", json!({ "accent": custom }))?;
        let shot = client.screenshot(&format!("value-contrast-{theme}-custom"))?;
        check(
            shot["inspect"]["appearance"]["accent_color"] == custom,
            "Develop shows the custom accent",
        )?;
    }
    client.call(
        "ui.theme",
        json!({ "name": "graphite", "accent": "theme" }),
    )?;
    Ok(())
}
