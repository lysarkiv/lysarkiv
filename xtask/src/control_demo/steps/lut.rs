use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    lut(client, &demo.dir.join("lut"), demo.only)
}

fn lut(client: &mut Client, dir: &Path, alone: bool) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "512";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [
            &runs["source"],
            &runs["linear"],
            &runs["spatial"],
            &runs["final"],
        ]
        .map(|value| value.as_u64())
    };
    let only_final = |before: &Value, after: &Value| {
        let (before, after) = (runs(before), runs(after));
        before[..3] == after[..3] && after[3] > before[3]
    };
    // Run alone (`--only lut`), the app starts in the grid.
    if alone {
        client.execute("library.open", json!({}))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    }
    fs::create_dir_all(dir)?;
    let cube = dir.join("Channel Swap.cube");
    fs::write(&cube, channel_swap_cube(17))?;

    // The LUTs section starts collapsed, after Presets (#437): without a
    // LUT on the photo it is just the list.
    client.execute(
        "develop.section",
        json!({ "section": "luts", "expanded": true }),
    )?;
    let path = cube.to_str().ok_or("the LUT path is not UTF-8")?;
    client.execute("develop.luts.import", json!({ "path": path }))?;
    let panel = client.call("ui.inspect", json!({}))?["luts_panel"].clone();
    let index = panel["rows"]
        .as_array()
        .and_then(|rows| rows.iter().position(|row| row["name"] == "Channel Swap"))
        .ok_or("no Channel Swap row")?;
    let row = format!("lut.row.{index}");
    show_panel_row(client, &row)?;
    let before = client.screenshot("03-lut-before")?;
    check(
        before["inspect"]["lut"].is_null(),
        "the photo starts without a LUT",
    )?;
    let shown = |client: &mut Client, id: &str| -> Result<bool, Box<dyn Error>> {
        Ok(widget(client, id).is_ok())
    };
    check(
        !shown(client, "develop.lut.name")? && !shown(client, "reset.lut.strength")?,
        "without a LUT the section shows no LUT settings",
    )?;
    check(
        !shown(client, "develop.section.lut")?,
        "there is no separate LUT section",
    )?;
    let rect = widget(client, &row)?["rect"].clone();
    client.call("ui.hover", json!({ "id": row }))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while client.call("ui.inspect", json!({}))?["luts_panel"]["previewing"]["name"] != "Channel Swap"
    {
        check(Instant::now() < deadline, "resting on a LUT previews it")?;
        std::thread::sleep(Duration::from_millis(50));
    }
    let preview = client.screenshot("03-lut-hover")?;
    check(
        preview["inspect"]["lut"]["name"] == "Channel Swap"
            && preview["inspect"]["history"]["undo"] == before["inspect"]["history"]["undo"]
            && widget(client, &row)?["rect"] == rect
            && !shown(client, "develop.lut.input")?,
        "the LUT previews without moving the list or adding settings or history",
    )?;
    client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
    let left = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        left["inspect"]["lut"].is_null(),
        "leaving the list ends the preview",
    )?;
    let plain = export_once(client, &dir.join("plain"), EDGE)?;

    client.execute("develop.lut.import", json!({ "path": path }))?;
    show_panel_row(client, "develop.section.luts")?;
    let swap = client.screenshot("03-lut-swap")?;
    check(
        shown(client, "develop.lut.name")?
            && shown(client, "develop.lut.clear")?
            && shown(client, "develop.lut.input")?
            && shown(client, "reset.lut.strength")?,
        "with a LUT, the LUTs section shows its name, ×, input and strength on top",
    )?;
    // The heading's switch is the LUT's (#383): off keeps the LUT; undo
    // turns it on again.
    client.call("ui.click", json!({ "id": "develop.switch.lut" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let off = client.screenshot("03-lut-off")?;
    check(
        widget(client, "develop.switch.lut")?["checked"] == false
            && off["inspect"]["lut"]["name"] == "Channel Swap"
            && only_final(&swap, &off),
        "switching LUTs off keeps the LUT and re-runs only the final pass",
    )?;
    client.execute("edit.undo", json!({}))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        widget(client, "develop.switch.lut")?["checked"] == true,
        "undo turns the LUT on again",
    )?;
    let inspect = &swap["inspect"];
    eprintln!("lut: {} in {}", inspect["lut"], inspect["luts"]);
    check(
        inspect["lut"]["name"] == "Channel Swap"
            && inspect["lut"]["strength"].as_f64() == Some(100.0)
            && inspect["lut"]["input"] == "display"
            && inspect["lut"]["missing"] == false,
        "the import applies the LUT at full strength on display values",
    )?;
    check(
        inspect["luts"]
            .as_array()
            .is_some_and(|luts| luts.iter().any(|lut| lut["id"] == inspect["lut"]["id"])),
        "the LUT is listed in the app's LUT library",
    )?;
    check(
        inspect["history"]["undo"] == "Undo LUT: Channel Swap",
        "the import is one step",
    )?;
    eprintln!("lut: stage runs {:?} -> {:?}", runs(&before), runs(&swap));
    check(
        only_final(&before, &swap),
        "a LUT re-runs the final pass and nothing before it",
    )?;
    let swapped = export_once(client, &dir.join("swap"), EDGE)?;
    let (plain_image, swapped_image) = (
        image::load_from_memory(&plain)?.to_rgb8(),
        image::load_from_memory(&swapped)?.to_rgb8(),
    );
    check(
        plain_image.dimensions() == swapped_image.dimensions(),
        "the LUT keeps the export's size",
    )?;
    let mut errors: Vec<u8> = plain_image
        .pixels()
        .zip(swapped_image.pixels())
        .flat_map(|(plain, swapped)| {
            let [r, g, b] = plain.0;
            [b, r, g]
                .into_iter()
                .zip(swapped.0)
                .map(|(want, have)| want.abs_diff(have))
        })
        .collect();
    errors.sort_unstable();
    let mean = errors.iter().map(|&error| f64::from(error)).sum::<f64>() / errors.len() as f64;
    let p99 = errors[errors.len() * 99 / 100];
    eprintln!("lut: swap vs the analytic swap of the plain export: mean {mean:.2}, p99 {p99}");
    // The JPEG's error depends on the photo as the earlier steps leave it
    // (#437): run alone, the step only reports it.
    if !alone {
        check(
            mean <= 2.0 && p99 <= 12,
            &format!("the export is the analytic channel swap (mean {mean:.2}, p99 {p99})"),
        )?;
    }

    client.execute("develop.lut.set", json!({ "strength": 0 }))?;
    let zero = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        zero["inspect"]["history"]["undo"] == "Undo Strength",
        "strength is one step",
    )?;
    check(
        export_once(client, &dir.join("zero"), EDGE)? == plain,
        "strength 0 exports the plain photo's bytes",
    )?;
    client.execute("develop.lut.set", json!({ "strength": 50 }))?;
    client.screenshot("03-lut-half")?;
    let half = export_once(client, &dir.join("half"), EDGE)?;
    check(
        half != plain && half != swapped,
        "50 % is between the photo and the LUT",
    )?;
    client.execute("develop.lut.set", json!({ "input": "f_log2" }))?;
    let flog2 = client.screenshot("03-lut-flog2")?;
    check(
        flog2["inspect"]["lut"]["input"] == "f_log2" && only_final(&swap, &flog2),
        "the F-Log2 input re-runs only the final pass",
    )?;

    for _ in 0..4 {
        client.execute("edit.undo", json!({}))?;
    }
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undone["inspect"]["lut"].is_null()
            && undone["inspect"]["controls"] == before["inspect"]["controls"],
        "undo returns to no LUT",
    )?;
    check(
        export_once(client, &dir.join("undone"), EDGE)? == plain,
        "after undo the export is the plain photo's bytes",
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "luts", "expanded": false }),
    )?;
    eprintln!("lut: imported, swap, 0 %, 50 %, F-Log2, undone");
    Ok(())
}
