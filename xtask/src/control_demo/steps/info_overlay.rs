use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    info_overlay(client)
}

/// The Loupe's info overlay (#317): Info 1 and Info 2 over the first
/// photo, always shown for the screenshots, and Settings ▸ Info Overlay.
/// Ends in the grid with the overlay off and shown briefly again.
fn info_overlay(client: &mut Client) -> Result<(), Box<dyn Error>> {
    if client.call("ui.inspect", json!({}))?["mode"] != "library" {
        client.execute("view.grid", json!({}))?;
    }
    let grid = client.call("ui.inspect", json!({}))?;
    check(
        grid["info_overlay"]["visible"] == false,
        "no info overlay in the grid",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("view.loupe", json!({}))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("info_overlay.briefly", json!({ "enabled": false }))?;
    for (show, name) in [("info1", "loupe-info-1"), ("info2", "loupe-info-2")] {
        // I cycles Off, Info 1, Info 2: one press per set.
        client.execute("view.info_overlay", json!({}))?;
        let shot = client.screenshot(name)?;
        let overlay = &shot["inspect"]["info_overlay"];
        let lines = overlay["lines"].as_array().map_or(0, Vec::len);
        check(
            overlay["mode"] == show && overlay["visible"] == true && (1..=3).contains(&lines),
            &format!("I shows {show} over the Loupe's photo: {overlay}"),
        )?;
        let file = shot["inspect"]["file"].as_str().unwrap_or_default();
        if show == "info1" {
            check(
                overlay["lines"][0]
                    .as_str()
                    .is_some_and(|line| !line.is_empty() && file.ends_with(line)),
                &format!("Info 1 starts with the file name of {file}: {overlay}"),
            )?;
        } else {
            check(
                overlay["lines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .all(|line| !line.contains('{') && line.trim() == line),
                &format!("Info 2's missing values collapse: {overlay}"),
            )?;
        }
    }
    client.execute("view.info_overlay", json!({}))?;
    let off = client.call("ui.inspect", json!({}))?;
    check(
        off["info_overlay"]["mode"] == "off" && off["info_overlay"]["visible"] == false,
        "a third I turns it off",
    )?;
    client.execute("app.settings", json!({}))?;
    let shot = client.call(
        "ui.screenshot",
        json!({ "name": "settings-info-overlay", "window": "settings" }),
    )?;
    let settings = &shot["inspect"]["settings"];
    check(
        settings["visible"] == true
            && settings["info_overlay"]["show"] == "always"
            && settings["info_overlay"]["info1"][0] == "{filename}",
        &format!("Settings shows the Info Overlay section: {settings}"),
    )?;
    client.execute("info_overlay.briefly", json!({ "enabled": true }))?;
    client.execute("app.settings", json!({ "shown": false }))?;
    client.execute("view.grid", json!({}))?;
    eprintln!("info overlay: Info 1, Info 2, off, and Settings");
    Ok(())
}
