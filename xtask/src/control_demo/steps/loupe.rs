use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    loupe(client)
}

/// The Loupe (#190): one photo large, the Info panel beside it, the
/// filmstrip below and no develop controls. Culling and stepping work as
/// in the Library. Ends in the grid in Graphite with the photo unrated.
fn loupe(client: &mut Client) -> Result<(), Box<dyn Error>> {
    // Compare's Done has ended in the grid, where `view.grid` is disabled.
    if client.call("ui.inspect", json!({}))?["mode"] != "library" {
        client.execute("view.grid", json!({}))?;
    }
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("view.loupe", json!({}))?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let inspect = &settled["inspect"];
    check(inspect["mode"] == "loupe", "E opens the Loupe")?;
    let first = inspect["file"].as_str().unwrap_or_default().to_owned();
    let layout = &inspect["layout"];
    check(
        layout["view"] == "loupe" && layout["side_panel"] == true && layout["filmstrip"] == true,
        &format!("the Loupe shows the Info panel and the filmstrip: {layout}"),
    )?;
    // #191's Info panel shows the Loupe's photo.
    let info = &inspect["info"];
    check(
        info["shown"] == true
            && info["photo"]
                .as_str()
                .is_some_and(|photo| first.ends_with(photo)),
        &format!("the Info panel shows {first}: {info}"),
    )?;
    let widgets = client.call("ui.widgets", json!({}))?;
    let ids: Vec<&str> = widgets["widgets"]
        .as_array()
        .map(|widgets| {
            widgets
                .iter()
                .filter_map(|widget| widget["id"].as_str())
                .collect()
        })
        .unwrap_or_default();
    check(
        ids.contains(&"info") && ids.contains(&"cull.status"),
        "the Info panel and the culling chip show",
    )?;
    check(
        !ids.iter().any(|id| id.starts_with("slider.")),
        "no develop control shows in the Loupe",
    )?;
    client.check_labelled("the Loupe")?;

    client.execute("cull.rate", json!({ "stars": 2 }))?;
    let rated = client.call("ui.inspect", json!({}))?;
    check(
        rated["library"]["culling"]["rating"] == 2,
        &format!("2 rates the Loupe's photo: {}", rated["library"]["culling"]),
    )?;
    client.execute("nav.step", json!({ "delta": 1 }))?;
    let stepped = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        stepped["inspect"]["mode"] == "loupe" && stepped["inspect"]["file"] != first.as_str(),
        "Right steps to the next photo in the Loupe",
    )?;
    // #196: the step's first frame replaced the stand-in only once complete.
    let handover = &stepped["inspect"]["render"]["handover"];
    check(
        handover["shown"]["complete"] == true,
        &format!("a complete frame replaced the stand-in: {handover}"),
    )?;
    let stepped_file = stepped["inspect"]["file"].as_str().unwrap_or_default();
    check(
        stepped["inspect"]["info"]["photo"]
            .as_str()
            .is_some_and(|photo| stepped_file.ends_with(photo)),
        "the Info panel follows the step",
    )?;
    client.execute("nav.step", json!({ "delta": -1 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let shot = client.screenshot("11-graphite-loupe")?;
    check(
        shot["inspect"]["file"] == first.as_str(),
        "Left steps back to the first photo",
    )?;

    client.call("ui.theme", json!({ "name": "warm" }))?;
    let warm = client.screenshot("11-warm-loupe")?;
    check(
        warm["inspect"]["appearance"]["theme"] == "warm" && warm["inspect"]["mode"] == "loupe",
        "the Loupe in Warm",
    )?;
    client.call("ui.theme", json!({ "name": "graphite" }))?;
    client.execute("cull.rate", json!({ "stars": 0 }))?;

    // Space in the Loupe toggles the zoom (#196), and back to Fit.
    let commands = client.call("commands.list", json!({}))?;
    let space = |id: &str| {
        commands.as_array().into_iter().flatten().any(|command| {
            command["id"] == id
                && command["keys"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|key| key["scope"] == "loupe" && key["key"] == "Space")
        })
    };
    check(
        space("view.toggle_zoom") && !space("view.grid"),
        "Space is view.toggle_zoom in the Loupe",
    )?;
    let zoom = |settled: &Value| number(&settled["inspect"]["render"]["view"]["zoom"]);
    let fit = zoom(&client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?)
        .ok_or("no Loupe zoom")?;
    client.execute("view.toggle_zoom", json!({}))?;
    let zoomed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        zoomed["inspect"]["mode"] == "loupe" && zoom(&zoomed).is_some_and(|zoom| zoom > fit),
        &format!(
            "view.toggle_zoom zooms in the Loupe from {fit}: {:?}",
            zoom(&zoomed)
        ),
    )?;
    client.execute("view.toggle_zoom", json!({}))?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        zoom(&back).is_some_and(|zoom| (zoom - fit).abs() < 1e-9),
        "and back to Fit",
    )?;

    client.execute("view.grid", json!({}))?;
    let grid = client.call("ui.inspect", json!({}))?;
    check(grid["mode"] == "library", "the Loupe returns to the grid")?;
    eprintln!("loupe: shown, rated, stepped, zoomed, graphite and warm");
    Ok(())
}
