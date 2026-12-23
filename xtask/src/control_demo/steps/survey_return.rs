use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    let start = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
        .clone();
    let source = fs::read_dir(demo.folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|path| path.extension().is_some_and(|ext| ext == "pef"))
        .ok_or("the Survey return demo needs a PEF fixture")?;
    let folder = demo.dir.join("survey-return");
    fs::create_dir_all(&folder)?;
    for index in 0..120 {
        let target = folder.join(format!("photo-{index:03}.pef"));
        if fs::hard_link(&source, &target).is_err() {
            fs::copy(&source, &target)?;
        }
    }
    client.execute("library.open_folder", json!({ "path": folder }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("view.info", json!({ "shown": true }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("library.select", json!({ "index": 90 }))?;
    client.execute("library.select", json!({ "index": 91, "extend": true }))?;
    let before = client.screenshot("01-survey-return-before")?;
    let tile = widget(client, "grid.91")?["rect"].clone();
    check_visible(client, 91)?;
    client.execute("library.survey", json!({}))?;
    let surveying = client.screenshot("01-survey-return-survey")?;
    check(surveying["inspect"]["mode"] == "survey", "Survey is open")?;
    let survey = widget(client, "survey")?["rect"].clone();
    let info = widget(client, "info")?["rect"].clone();
    check(
        number(&survey["x"]).ok_or("Survey left")?
            + number(&survey["width"]).ok_or("Survey width")?
            == number(&info["x"]).ok_or("Info left")?,
        "Info is beside Survey, not over its tiles",
    )?;
    client.execute("view.grid", json!({}))?;
    let after = client.screenshot("01-survey-return-after")?;
    check(
        same_photo(
            &before["inspect"]["library"]["current"],
            &after["inspect"]["library"]["current"],
        )
            && after["inspect"]["library"]["selection"] == 2
            && widget(client, "grid.91")?["rect"] == tile,
        "Survey returns to the exact Grid position and selection",
    )?;
    check_visible(client, 91)?;

    // Keep the viewport at 90 while adding the distant photo, then make
    // 90 current again by toggling it out and back into the selection.
    client.execute("library.select", json!({ "index": 90 }))?;
    client.execute("library.select", json!({ "index": 15, "toggle": true }))?;
    client.execute("library.select", json!({ "index": 90, "toggle": true }))?;
    client.execute("library.select", json!({ "index": 90, "toggle": true }))?;
    check_visible(client, 90)?;
    client.execute("library.survey", json!({}))?;
    client.execute("survey.activate", json!({ "index": 0 }))?;
    client.execute("survey.end", json!({}))?;
    let changed = client.screenshot("01-survey-return-changed")?;
    check(
        changed["inspect"]["library"]["selected"] == 15
            && changed["inspect"]["library"]["selection"] == 2,
        "Survey's changed current photo stays current and selected",
    )?;
    check_visible(client, 15)?;

    client.execute("view.info", json!({ "shown": start["layout"]["info"] }))?;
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
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
        .clone();
    for key in ["source", "photos", "selected"] {
        check(
            back["library"][key] == start["library"][key],
            &format!("Library {key} restored after Survey return"),
        )?;
    }
    check(
        back["layout"]["info"] == start["layout"]["info"],
        "Info restored after Survey return",
    )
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
