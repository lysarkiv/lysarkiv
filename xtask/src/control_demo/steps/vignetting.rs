use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    vignetting(client, &demo.dir.join("vignetting"))
}

/// Vignetting (#189): Lens ▸ Vignetting Correction (process 10) brightens
/// the corners of the open photo, further beyond 100 (#204), and Effects'
/// Post-Crop Vignette darkens them; each re-runs only the final pass, the
/// falloff and vignette previews show their shapes in greys without being
/// an edit, Warm shows both, and back at 0 the export is byte-identical to
/// the one before.
fn vignetting(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const LENS: &str = "lens.vignetting";
    const VIGNETTE: &str = "effects.vignette";
    const AMOUNT: f64 = 60.0;
    const BEYOND: f64 = 150.0;
    const EFFECT: f64 = -60.0;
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
    let controls = |shot: &Value| shot["inspect"]["controls"].clone();
    // The corners' mean luma over the centre's, from the JPEG.
    let corners = |jpeg: &[u8]| -> Result<f64, Box<dyn Error>> {
        let image = image::load_from_memory(jpeg)?.to_luma8();
        let (width, height) = image.dimensions();
        let patch = (width.min(height) / 16).max(1);
        let mean = |x0: u32, y0: u32| {
            let mut sum = 0.0;
            for y in y0..y0 + patch {
                for x in x0..x0 + patch {
                    sum += f64::from(image.get_pixel(x, y).0[0]);
                }
            }
            sum / f64::from(patch * patch)
        };
        let (right, bottom) = (width - patch, height - patch);
        let corner = (mean(0, 0) + mean(right, 0) + mean(0, bottom) + mean(right, bottom)) / 4.0;
        let centre = mean((width - patch) / 2, (height - patch) / 2);
        Ok(corner / centre.max(1.0))
    };
    let inspect = client.call("ui.inspect", json!({}))?;
    check(
        inspect["lens"]["vignetting"]["available"] == true,
        "a new import's process offers Lens ▸ Vignetting Correction",
    )?;
    for section in ["lens", "lens_vignetting"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": true }),
        )?;
    }
    show_panel_row(client, "slider.lens.vignetting_y")?;
    let before = client.screenshot("03-vignetting-before")?;
    check(
        controls(&before)[LENS].as_f64() == Some(0.0)
            && controls(&before)[VIGNETTE].as_f64() == Some(0.0),
        "Vignetting and the vignette start at 0",
    )?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;
    let plain_corners = corners(&plain)?;

    client.execute("develop.set", json!({ LENS: AMOUNT }))?;
    let lens = client.screenshot("03-vignetting-lens")?;
    eprintln!(
        "vignetting: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&lens)
    );
    check(
        controls(&lens)[LENS].as_f64() == Some(AMOUNT),
        "develop.set reaches Vignetting Correction",
    )?;
    check(
        only_final(&before, &lens),
        "Vignetting re-runs the final pass and nothing before it",
    )?;
    let corner_ev = number(&lens["inspect"]["lens"]["vignetting"]["corner_ev"]).unwrap_or(0.0);
    check(
        (corner_ev - AMOUNT / 50.0).abs() < 1e-6,
        &format!("ui.inspect reports the corners' gain ({corner_ev} EV)"),
    )?;
    let lifted = export_once(client, &dir.join("lens"), EDGE)?;
    let lifted_corners = corners(&lifted)?;
    check(
        lifted_corners > plain_corners,
        &format!("the export's corners brighten ({plain_corners:.3} -> {lifted_corners:.3})"),
    )?;
    // Beyond 100 (#204) it goes on at 2 EV per 100: 3 EV at 150.
    client.execute("develop.set", json!({ LENS: BEYOND }))?;
    let beyond = client.screenshot("03-vignetting-lens-150")?;
    let corner_ev = number(&beyond["inspect"]["lens"]["vignetting"]["corner_ev"]).unwrap_or(0.0);
    check(
        controls(&beyond)[LENS].as_f64() == Some(BEYOND) && (corner_ev - 3.0).abs() < 1e-6,
        &format!("Vignetting Correction reaches {BEYOND} ({corner_ev} EV)"),
    )?;
    let further = corners(&export_once(client, &dir.join("lens-150"), EDGE)?)?;
    check(
        further > lifted_corners,
        &format!("beyond 100 the corners brighten further ({lifted_corners:.3} -> {further:.3})"),
    )?;
    client.execute("develop.set", json!({ LENS: AMOUNT }))?;

    let history = lens["inspect"]["history"]["undo"].clone();
    client.execute("view.detail_preview", json!({ "mode": "falloff" }))?;
    let falloff = client.screenshot("03-vignetting-falloff")?;
    check(
        falloff["inspect"]["detail_preview"] == "falloff"
            && falloff["inspect"]["history"]["undo"] == history
            && controls(&falloff) == controls(&lens),
        "the falloff preview shows the lens gain and is not an edit",
    )?;
    client.execute("view.detail_preview", json!({ "mode": "off" }))?;

    client.execute(
        "develop.section",
        json!({ "section": "lens_vignetting", "expanded": false }),
    )?;
    for section in ["effects", "effects_detail"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": true }),
        )?;
    }
    show_panel_row(client, "slider.effects.vignette_highlights")?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("develop.set", json!({ VIGNETTE: EFFECT }))?;
    let effect = client.screenshot("03-vignette-effect")?;
    check(
        only_final(&shown, &effect),
        "the vignette re-runs the final pass and nothing before it",
    )?;
    let darkened = export_once(client, &dir.join("effect"), EDGE)?;
    let darkened_corners = corners(&darkened)?;
    check(
        darkened_corners < lifted_corners,
        &format!("the vignette darkens the corners ({lifted_corners:.3} -> {darkened_corners:.3})"),
    )?;
    // Paint (#197), #189's display-referred vignette, is a style of it: one
    // step that re-runs only the final pass and changes the export.
    client.execute("develop.vignette_style", json!({ "style": "paint" }))?;
    let paint = client.screenshot("03-vignette-paint")?;
    check(
        only_final(&effect, &paint),
        "the vignette's style re-runs the final pass and nothing before it",
    )?;
    let painted = export_once(client, &dir.join("paint"), EDGE)?;
    check(
        painted != darkened && corners(&painted)? < lifted_corners,
        "the painted vignette darkens the corners its own way",
    )?;
    client.execute("develop.vignette_style", json!({ "style": "exposure" }))?;
    client.execute("view.detail_preview", json!({ "mode": "vignette" }))?;
    let mask = client.screenshot("03-vignette-preview")?;
    check(
        mask["inspect"]["detail_preview"] == "vignette" && controls(&mask) == controls(&effect),
        "the vignette preview shows its shape and is not an edit",
    )?;
    client.execute("view.detail_preview", json!({ "mode": "off" }))?;

    // Both in Warm, collapsed: the Effects heading names the vignette.
    client.execute(
        "develop.section",
        json!({ "section": "effects_detail", "expanded": false }),
    )?;
    client.call("ui.theme", json!({ "name": "warm" }))?;
    client.execute(
        "develop.section",
        json!({ "section": "lens_vignetting", "expanded": true }),
    )?;
    show_panel_row(client, "slider.effects.vignette")?;
    client.screenshot("08-warm-vignetting")?;
    client.execute(
        "develop.section",
        json!({ "section": "effects", "expanded": false }),
    )?;
    let summary = client.call(
        "ui.widgets",
        json!({ "contains": "develop.effects.summary" }),
    )?;
    check(
        summary["widgets"]
            .as_array()
            .is_some_and(|widgets| widgets.len() == 1),
        "a collapsed Effects heading names the changed vignette",
    )?;
    client.screenshot("08-warm-vignetting-collapsed")?;
    client.call("ui.theme", json!({ "name": "graphite" }))?;

    client.execute("develop.set", json!({ LENS: 0.0, VIGNETTE: 0.0 }))?;
    for section in ["lens_vignetting", "lens"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": false }),
        )?;
    }
    let again = export_once(client, &dir.join("restored"), EDGE)?;
    check(
        again == plain,
        "back at 0 the export is byte-identical to the one before",
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!(
        "vignetting: corners/centre {plain_corners:.3} -> lens {AMOUNT} {lifted_corners:.3} -> vignette {EFFECT} {darkened_corners:.3}, restored"
    );
    Ok(())
}
