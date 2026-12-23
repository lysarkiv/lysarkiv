use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    // Later steps expect the catalog, source, selection, Info and window
    // as this step found them.
    let start = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
        .clone();
    let scale = number(&start["window"]["scale_factor"]).unwrap_or(1.0);
    let size = (
        number(&start["window"]["width"]).ok_or("no window width")? / scale,
        number(&start["window"]["height"]).ok_or("no window height")? / scale,
    );
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    let source = fs::read_dir(demo.folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|path| path.extension().is_some_and(|ext| ext == "pef"))
        .ok_or("the Grid return demo needs a PEF fixture")?;
    let folder = demo.dir.join("grid-return");
    fs::create_dir_all(&folder)?;
    for index in 0..80 {
        let target = folder.join(format!("photo-{index:03}.pef"));
        if fs::hard_link(&source, &target).is_err() {
            fs::copy(&source, &target)?;
        }
    }
    client.execute("library.open_folder", json!({ "path": folder }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("view.info", json!({ "shown": true }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("library.select", json!({ "index": 60 }))?;
    let before = client.screenshot("01-grid-return-before")?;
    let tile = widget(client, "grid.60")?["rect"].clone();
    check_visible(client, 60)?;
    client.execute("library.open", json!({}))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("view.grid", json!({}))?;
    let returned = client.screenshot("01-grid-return-after")?;
    check(
        same_photo(
            &before["inspect"]["library"]["current"],
            &returned["inspect"]["library"]["current"],
        )
            && returned["inspect"]["library"]["selected"] == 60
            && widget(client, "grid.60")?["rect"] == tile,
        "Develop returns to the same photo and exact Grid position with Info open",
    )?;
    check_visible(client, 60)?;

    client.execute("library.open", json!({}))?;
    client.execute("nav.open", json!({ "index": 10 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("view.grid", json!({}))?;
    let moved = client.screenshot("01-grid-return-filmstrip")?;
    check(
        moved["inspect"]["library"]["selected"] == 10,
        "the filmstrip's photo stays current on return",
    )?;
    check_visible(client, 10)?;

    client.execute("view.info", json!({ "shown": start["layout"]["info"] }))?;
    // Remove from Catalog… never touches the files; delete them after.
    client.execute(
        "library.folder.remove",
        json!({ "folder": folder.to_str().ok_or("not UTF-8")?, "confirm": true }),
    )?;
    fs::remove_dir_all(&folder)?;
    let source = &start["library"]["source"];
    let mut params = json!({ "kind": source["kind"] });
    for key in ["path", "id"] {
        if !source[key].is_null() && (key == "path" || source["kind"] != "folder") {
            params[key] = source[key].clone();
        }
    }
    client.execute("library.source", params)?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    if let Some(index) = start["library"]["selected"].as_u64() {
        client.execute("library.select", json!({ "index": index }))?;
    }
    client.call(
        "window.resize",
        json!({ "width": size.0, "height": size.1 }),
    )?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
        .clone();
    for key in ["source", "photos", "selected"] {
        check(
            back["library"][key] == start["library"][key],
            &format!("the Library's {key} is as before the Grid return step"),
        )?;
    }
    let window_restored = ["width", "height", "scale_factor", "visible"]
        .into_iter()
        .all(|key| back["window"][key] == start["window"][key]);
    check(
        back["layout"]["info"] == start["layout"]["info"] && window_restored,
        "Info and the window are as before the Grid return step",
    )?;
    Ok(())
}

fn check_visible(client: &mut Client, index: usize) -> Result<(), Box<dyn Error>> {
    let grid = widget(client, "grid")?["rect"].clone();
    let tile = widget(client, &format!("grid.{index}"))?["rect"].clone();
    let top = number(&tile["y"]).ok_or("tile top")?;
    let bottom = top + number(&tile["height"]).ok_or("tile height")?;
    let grid_top = number(&grid["y"]).ok_or("grid top")?;
    let grid_bottom = grid_top + number(&grid["height"]).ok_or("grid height")?;
    check(
        top >= grid_top - 0.5 && bottom <= grid_bottom + 0.5,
        &format!("photo {index} is fully visible in the Grid"),
    )
}
