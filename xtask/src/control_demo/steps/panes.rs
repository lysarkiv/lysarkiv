use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    panes(client)
}

/// Develop's resizable panes (#160): dragging the splitters widens the side
/// panel and heightens the filmstrip live; the sliders' tracks take the
/// width and the thumbnails grow with the strip; the photo refits without
/// re-running source, linear or spatial; `ui.layout` clamps to the
/// window's bounds; a double-click on each splitter resets its pane.
fn panes(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const WIDER: f64 = 160.0;
    const TALLER: f64 = 120.0;
    let rect = |client: &mut Client, id: &str| -> Result<Value, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id))
            .map(|widget| widget["rect"].clone())
            .ok_or_else(|| format!("no widget `{id}`").into())
    };
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    let before = client.screenshot("03-panes-default")?;
    let panes = before["inspect"]["layout"]["panes"].clone();
    eprintln!("panes: {panes}");
    let size = |panes: &Value, pane: &str| number(&panes[pane]["size"]).unwrap_or(-1.0);
    check(
        size(&panes, "side") == 280.0 && size(&panes, "filmstrip") == 80.0,
        "the panes start at today's sizes",
    )?;
    let slider = rect(client, "slider.light.exposure")?;
    let side = client.call("ui.widgets", json!({ "contains": "splitter." }))?;
    check(
        side["widgets"].as_array().is_some_and(|widgets| {
            widgets.len() == 2 && widgets.iter().all(|widget| widget["role"] == "slider")
        }),
        "both splitters are labelled sliders",
    )?;

    client.call(
        "ui.drag",
        json!({ "id": "splitter.side", "dx": -WIDER, "dy": 0 }),
    )?;
    client.call(
        "ui.drag",
        json!({ "id": "splitter.filmstrip", "dx": 0, "dy": -TALLER }),
    )?;
    let resized = client.screenshot("03-panes-resized")?;
    let panes = resized["inspect"]["layout"]["panes"].clone();
    eprintln!("resized: {panes}");
    check(
        size(&panes, "side") == 280.0 + WIDER && size(&panes, "filmstrip") == 80.0 + TALLER,
        "dragging the splitters resizes the panes",
    )?;
    check(
        number(&panes["filmstrip"]["thumbnail"]) == Some(56.0 + TALLER),
        "the thumbnails grow with the filmstrip",
    )?;
    let wide = rect(client, "slider.light.exposure")?;
    check(
        number(&wide["width"]) == number(&slider["width"]).map(|width| width + WIDER),
        "only the sliders' tracks take the width",
    )?;
    eprintln!(
        "panes: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&resized)
    );
    check(
        runs(&resized) == runs(&before) && runs(&before).iter().all(Option::is_some),
        "resizing the panes re-runs no develop stage",
    )?;

    // `ui.layout` clamps to the window's bounds: thumbnails never grow
    // past their stored 512 px.
    let largest = client.call("ui.layout", json!({ "pane": "filmstrip", "size": 2000 }))?;
    let scale = number(&resized["inspect"]["window"]["scale_factor"]).unwrap_or(1.0);
    let strip = &largest["panes"]["filmstrip"];
    eprintln!("largest filmstrip: {strip} at scale {scale}");
    check(
        number(&strip["size"]) == number(&strip["max"])
            && number(&strip["thumbnail"]).is_some_and(|thumb| thumb * scale <= 512.5),
        "the filmstrip stops where its thumbnails would need more than 512 px",
    )?;
    client.call(
        "ui.layout",
        json!({ "pane": "filmstrip", "size": 80.0 + TALLER }),
    )?;

    for id in ["splitter.side", "splitter.filmstrip"] {
        client.call("ui.click", json!({ "id": id, "count": 2 }))?;
    }
    let reset = client.screenshot("03-panes-reset")?;
    let panes = &reset["inspect"]["layout"]["panes"];
    check(
        size(panes, "side") == 280.0 && size(panes, "filmstrip") == 80.0,
        "double-clicking each splitter resets its pane",
    )?;
    check(
        rect(client, "slider.light.exposure")? == slider,
        "the sliders are as before",
    )?;
    check(
        runs(&reset) == runs(&before),
        "resetting the panes re-runs no develop stage",
    )
}
