use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    info_overlay_size(client)
}

/// The info overlay's Small / Medium / Large sizes (#344): Info 1 over the
/// Loupe's first photo at each size, its first line taller each time, and
/// no status chip above it once the photo shows. Ends in the grid at
/// Medium with the overlay off.
fn info_overlay_size(client: &mut Client) -> Result<(), Box<dyn Error>> {
    if client.call("ui.inspect", json!({}))?["mode"] != "library" {
        client.execute("view.grid", json!({}))?;
    }
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("view.loupe", json!({}))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("info_overlay.briefly", json!({ "enabled": false }))?;
    // I cycles Off, Info 1, Info 2.
    client.execute("view.info_overlay", json!({}))?;
    let mut heights = Vec::new();
    for size in ["small", "medium", "large"] {
        client.execute("info_overlay.size", json!({ "size": size }))?;
        let shot = client.screenshot(&format!("loupe-info-overlay-{size}"))?;
        let overlay = &shot["inspect"]["info_overlay"];
        check(
            overlay["size"] == size && overlay["mode"] == "info1" && overlay["visible"] == true,
            &format!("the info overlay shows at {size}: {overlay}"),
        )?;
        let first = overlay["lines"][0].as_str().unwrap_or_default().to_owned();
        let (line, above) = first_line(client, &first)?;
        check(
            above.is_empty(),
            &format!("no status chip above the {size} overlay: {above:?}"),
        )?;
        heights.push(line);
    }
    check(
        heights.windows(2).all(|pair| pair[0] < pair[1]),
        &format!("the overlay's first line grows from small to large: {heights:?}"),
    )?;
    client.execute("info_overlay.size", json!({ "size": "medium" }))?;
    client.execute("view.info_overlay", json!({}))?;
    client.execute("view.info_overlay", json!({}))?;
    let off = client.call("ui.inspect", json!({}))?;
    check(
        off["info_overlay"]["mode"] == "off" && off["info_overlay"]["size"] == "medium",
        "the overlay is off again, at Medium",
    )?;
    client.execute("info_overlay.briefly", json!({ "enabled": true }))?;
    client.execute("view.grid", json!({}))?;
    eprintln!("info overlay sizes: small, medium and large, {heights:?} px lines");
    Ok(())
}

/// The height of the overlay's first line, `text`, and any text above it
/// in the viewport's left half: where the status chip was.
fn first_line(client: &mut Client, text: &str) -> Result<(f64, Vec<String>), Box<dyn Error>> {
    let found = client.call("ui.widgets", json!({}))?;
    let widgets = found["widgets"].as_array().ok_or("ui.widgets has no widgets")?;
    let rect = |widget: &Value| {
        let rect = &widget["rect"];
        ["x", "y", "width", "height"].map(|key| rect[key].as_f64().unwrap_or(f64::NAN))
    };
    let [vx, vy, vw, _] = widgets
        .iter()
        .find(|widget| widget["id"] == "develop.viewport")
        .map(rect)
        .ok_or("no develop.viewport widget")?;
    let inside = |[x, y, ..]: [f64; 4]| x >= vx && x < vx + vw / 2.0 && y >= vy;
    let texts = widgets.iter().filter(|widget| widget["role"] == "text");
    let line = texts
        .clone()
        .map(|widget| (widget, rect(widget)))
        .find(|(widget, rect)| widget["label"] == text && inside(*rect))
        .map(|(_, rect)| rect)
        .ok_or_else(|| format!("no overlay line `{text}` in the viewport"))?;
    let above = texts
        .filter(|widget| {
            let [x, y, _, height] = rect(widget);
            inside([x, y, 0.0, 0.0]) && y + height <= line[1]
        })
        .map(|widget| widget["label"].as_str().unwrap_or_default().to_owned())
        .collect();
    Ok((line[3], above))
}
