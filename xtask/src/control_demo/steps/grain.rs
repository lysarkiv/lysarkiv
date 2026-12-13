use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    grain(client, &demo.dir.join("grain"))
}

/// Film grain (#265): Effects ▸ Grain's Amount, Size and Roughness re-run
/// only the final pass, roughen the export the same way every time, show
/// in the collapsed Effects heading, and back at 0 the export is
/// byte-identical to the one before.
fn grain(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const AMOUNT: &str = "effects.grain_amount";
    const SIZE: &str = "effects.grain_size";
    const ROUGHNESS: &str = "effects.grain_roughness";
    const EDGE: &str = "1024";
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
    // The mean absolute difference between horizontal neighbours' luma:
    // grain raises it.
    let roughness = |jpeg: &[u8]| -> Result<f64, Box<dyn Error>> {
        let image = image::load_from_memory(jpeg)?.to_luma8();
        let (width, height) = image.dimensions();
        let mut sum = 0.0;
        for y in 0..height {
            for x in 1..width {
                let pair = (image.get_pixel(x - 1, y).0[0], image.get_pixel(x, y).0[0]);
                sum += f64::from(pair.0.abs_diff(pair.1));
            }
        }
        Ok(sum / f64::from((width - 1) * height))
    };
    for section in ["effects", "effects_grain"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": true }),
        )?;
    }
    show_panel_row(client, "slider.effects.grain_roughness")?;
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    let before = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let controls = &before["inspect"]["controls"];
    check(
        controls[AMOUNT].as_f64() == Some(0.0)
            && controls[SIZE].as_f64() == Some(25.0)
            && controls[ROUGHNESS].as_f64() == Some(50.0),
        "Grain starts off, Size 25 and Roughness 50",
    )?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;

    client.execute(
        "develop.set",
        json!({ AMOUNT: 50.0, SIZE: 40.0, ROUGHNESS: 70.0 }),
    )?;
    let on = client.screenshot("03-grain-on")?;
    eprintln!("grain: stage runs {:?} -> {:?}", runs(&before), runs(&on));
    let (plain_runs, on_runs) = (runs(&before), runs(&on));
    check(
        plain_runs[..3] == on_runs[..3] && on_runs[3] > plain_runs[3],
        "Grain re-runs the final pass and nothing before it",
    )?;
    let grained = export_once(client, &dir.join("on"), EDGE)?;
    let again = export_once(client, &dir.join("again"), EDGE)?;
    let (smooth, rough) = (roughness(&plain)?, roughness(&grained)?);
    check(
        rough > smooth + 0.5,
        &format!("the export shows the grain (neighbour difference {smooth:.2} -> {rough:.2})"),
    )?;
    check(
        again == grained,
        "a second export has the same grain, byte for byte",
    )?;

    client.execute(
        "develop.section",
        json!({ "section": "effects", "expanded": false }),
    )?;
    show_panel_row(client, "develop.section.effects")?;
    client.screenshot("03-grain-collapsed")?;
    let summary = client.call(
        "ui.widgets",
        json!({ "contains": "develop.effects.summary" }),
    )?;
    check(
        summary["widgets"].as_array().is_some_and(|widgets| {
            widgets.len() == 1
                && widgets[0]["label"]
                    .as_str()
                    .is_some_and(|label| label.contains("Grain 50"))
        }),
        &format!("a collapsed Effects heading names the grain: {summary}"),
    )?;

    client.execute(
        "develop.set",
        json!({ AMOUNT: 0.0, SIZE: 25.0, ROUGHNESS: 50.0 }),
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "effects_grain", "expanded": false }),
    )?;
    let restored = export_once(client, &dir.join("restored"), EDGE)?;
    check(
        restored == plain,
        "back at 0 the export is byte-identical to the one before",
    )?;
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!("grain: neighbour difference {smooth:.2} -> {rough:.2}, deterministic, restored");
    Ok(())
}
