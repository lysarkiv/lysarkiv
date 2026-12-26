use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    if cfg!(target_os = "macos") {
        client.call("ui.about_menu", json!({}))?;
    } else {
        client.execute("app.about", json!({}))?;
    }
    let state = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        state["inspect"]["about"]["open"] == true,
        "the application menu opens About Lysarkiv",
    )?;
    let about = client.call("ui.about_screenshot", json!({ "name": "about-lysarkiv" }))?;
    check_image(&demo.dir.join("about-lysarkiv.png"), &about)?;
    check(
        about["about"]["logo_visible"] == true
            && about["about"]["version"].as_str().is_some_and(|v| !v.is_empty())
            && about["about"]["build"].as_str().is_some_and(|v| !v.is_empty()),
        "About shows the Lysarkiv slide stack, version and build",
    )?;
    client.execute("app.about", json!({ "notices": true }))?;
    let notices = client.call("ui.about_screenshot", json!({ "name": "about-notices" }))?;
    check_image(&demo.dir.join("about-notices.png"), &notices)?;
    check(
        notices["about"]["showing_notices"] == true
            && notices["about"]["runtime_notices"].as_u64().is_some_and(|count| count > 0),
        "Credits & Notices lists runtime libraries",
    )?;
    client.execute("app.about", json!({ "shown": false }))?;
    let state = client.call("ui.inspect", json!({}))?;
    check(state["about"]["open"] == false, "About closes")?;
    Ok(())
}
