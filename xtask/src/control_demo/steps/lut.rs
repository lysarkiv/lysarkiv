use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    lut(client, &demo.dir.join("lut"))
}

fn lut(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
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
    fs::create_dir_all(dir)?;
    let cube = dir.join("Channel Swap.cube");
    fs::write(&cube, channel_swap_cube(17))?;

    // The section starts collapsed; it sits below Black & White.
    client.execute(
        "develop.section",
        json!({ "section": "lut", "expanded": true }),
    )?;
    show_panel_row(client, "slider.color.saturation")?;
    let before = client.screenshot("03-lut-before")?;
    check(
        before["inspect"]["lut"].is_null(),
        "the photo starts without a LUT",
    )?;
    let plain = export_once(client, &dir.join("plain"), EDGE)?;

    client.execute(
        "develop.lut.import",
        json!({ "path": cube.to_str().ok_or("the LUT path is not UTF-8")? }),
    )?;
    show_panel_row(client, "slider.lut.strength")?;
    let swap = client.screenshot("03-lut-swap")?;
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
        "the LUT is listed in the catalog's library",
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
    check(
        mean <= 2.0 && p99 <= 12,
        &format!("the export is the analytic channel swap (mean {mean:.2}, p99 {p99})"),
    )?;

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
        json!({ "section": "lut", "expanded": false }),
    )?;
    eprintln!("lut: imported, swap, 0 %, 50 %, F-Log2, undone");
    Ok(())
}
