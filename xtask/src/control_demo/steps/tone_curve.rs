use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    tone_curve(client, &demo.dir.join("tone-curve"))
}

/// The Tone Curve (#248): a point curve set by command, a region of the
/// parametric curve dragged on the plot and the target adjustment tool
/// dragged on the photo are one step each and re-run only the final pass;
/// the S curve adds contrast to the export; reset all, the export is the
/// plain photo's bytes, and undo returns to the photo's settings. Its own
/// export folders under `dir`; the section is collapsed again after.
fn tone_curve(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "512";
    const PLOT: &str = "develop.tone_curve.plot";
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
    let spread = |jpeg: &[u8]| -> Result<f64, Box<dyn Error>> {
        let luma = image::load_from_memory(jpeg)?.to_luma8().into_raw();
        let count = luma.len() as f64;
        let mean = luma.iter().map(|&v| f64::from(v)).sum::<f64>() / count;
        let variance = luma
            .iter()
            .map(|&v| (f64::from(v) - mean).powi(2))
            .sum::<f64>()
            / count;
        Ok(variance.sqrt())
    };
    let curve = |shot: &Value| shot["inspect"]["tone_curve"].clone();

    // The section starts collapsed, last in the panel.
    client.execute(
        "develop.section",
        json!({ "section": "tone_curve", "expanded": true }),
    )?;
    client.execute("develop.tone_curve.channel", json!({ "channel": "rgb" }))?;
    show_panel_row(client, PLOT)?;
    let before = client.screenshot("03-tone-curve-before")?;
    check(
        curve(&before)["edited"] == json!([]) && curve(&before)["channel"] == "rgb",
        "the photo starts with a straight curve",
    )?;
    let plain = export_once(client, &dir.join("plain"), EDGE)?;

    // An S curve on RGB by command.
    client.execute(
        "develop.tone_curve.points",
        json!({ "channel": "rgb", "points": "0:0,64:48,192:208,255:255" }),
    )?;
    let s_curve = client.screenshot("03-tone-curve-s")?;
    check(
        s_curve["inspect"]["history"]["undo"] == "Undo Tone Curve RGB"
            && curve(&s_curve)["points"]["rgb"]
                == json!([[0.0, 0.0], [64.0, 48.0], [192.0, 208.0], [255.0, 255.0]]),
        "the points are one step",
    )?;
    eprintln!(
        "tone curve: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&s_curve)
    );
    check(
        only_final(&before, &s_curve),
        "a curve re-runs the final pass and nothing before it",
    )?;
    let contrasty = export_once(client, &dir.join("s-curve"), EDGE)?;
    let (flat, steep) = (spread(&plain)?, spread(&contrasty)?);
    eprintln!("tone curve: luma spread {flat:.1} -> {steep:.1} with the S curve");
    check(
        steep > flat + 1.0,
        "the S curve adds contrast to the export",
    )?;

    // The parametric curve: a drag up on the plot over the darks.
    client.execute(
        "develop.tone_curve.channel",
        json!({ "channel": "parametric" }),
    )?;
    show_panel_row(client, PLOT)?;
    client.call(
        "ui.drag",
        json!({ "id": PLOT, "x": 0.35, "y": 0.6, "dx": 0, "dy": -30 }),
    )?;
    let region = client.screenshot("03-tone-curve-parametric")?;
    check(
        region["inspect"]["controls"]["tone_curve.darks"].as_f64() > Some(0.0)
            && region["inspect"]["history"]["undo"] == "Undo Curve Darks",
        "a drag on the plot raises Darks as one step",
    )?;
    check(
        only_final(&s_curve, &region),
        "a region re-runs only the final pass",
    )?;

    // The target adjustment tool, on the RGB curve: a drag up on the photo.
    client.execute("develop.tone_curve.channel", json!({ "channel": "rgb" }))?;
    client.execute("develop.tone_curve.target", json!({ "armed": true }))?;
    client.call(
        "ui.drag",
        json!({ "id": "develop.viewport", "dx": 0, "dy": -40 }),
    )?;
    let target = client.screenshot("03-tone-curve-target")?;
    check(
        curve(&target)["targeting"] == true
            && target["inspect"]["history"]["undo"] == "Undo Tone Curve RGB"
            && curve(&target)["points"]["rgb"] != curve(&s_curve)["points"]["rgb"],
        "a drag on the photo moves the RGB curve as one step",
    )?;
    client.execute("develop.tone_curve.target_cancel", json!({}))?;

    // Reset: the identity curve exports the plain photo's bytes.
    client.execute("develop.tone_curve.reset", json!({}))?;
    let reset = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        curve(&reset)["edited"] == json!([])
            && reset["inspect"]["history"]["undo"] == "Undo Reset Tone Curve",
        "reset is one step",
    )?;
    check(
        export_once(client, &dir.join("reset"), EDGE)? == plain,
        "reset, the export is the plain photo's bytes",
    )?;
    for _ in 0..4 {
        client.execute("edit.undo", json!({}))?;
    }
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        curve(&undone)["edited"] == json!([])
            && undone["inspect"]["controls"] == before["inspect"]["controls"],
        "undo returns to the photo's settings",
    )?;
    client.execute(
        "develop.tone_curve.channel",
        json!({ "channel": "parametric" }),
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "tone_curve", "expanded": false }),
    )?;
    eprintln!("tone curve: S curve, darks, target, reset, undone");
    Ok(())
}
