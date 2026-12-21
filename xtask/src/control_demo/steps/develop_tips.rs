use super::*;

/// The Develop tips (#412): the panel title's ? opens them, in both
/// themes, and a click on the photo closes them.
pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    // Run alone (`--only develop-tips`), the app starts in the grid.
    if client.call("ui.inspect", json!({}))?["mode"] != "develop" {
        client.execute("library.open", json!({}))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    }
    for theme in ["graphite", "warm"] {
        client.call("ui.theme", json!({ "name": theme, "accent": "theme" }))?;
        client.call("ui.click", json!({ "id": "develop.tips" }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        client.screenshot(&format!("develop-tips-{theme}"))?;
        client.call("ui.click", json!({ "id": "develop.viewport" }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    }
    client.call("ui.theme", json!({ "name": "graphite", "accent": "theme" }))?;
    Ok(())
}
