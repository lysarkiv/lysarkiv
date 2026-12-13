use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    defringe(client, &demo.dir.join("defringe"))
}

/// Lens ▸ Defringe (#173) at 100 %: `develop.defringe` is one step that
/// re-runs only the spatial stage, `ui.inspect` reports it, the export
/// changes, the closed group and the collapsed Lens heading name the
/// amounts, and reset the export is byte-identical to the one before.
/// The screenshots pan to the GFX fixture's lamp post, whose white globes
/// and the grilles behind carry the colour edges Defringe visibly cleans
/// (the fixture has no wide-open axial fringe; the clock in the middle
/// barely changes).
fn defringe(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const AMOUNT: f64 = 20.0;
    const EDGE: &str = "1024";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    let report = |shot: &Value| shot["inspect"]["lens"]["defringe"].clone();
    for section in ["lens", "lens_defringe"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": true }),
        )?;
    }
    show_panel_row(client, "slider.lens.defringe_green_hue_max")?;
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    pan_to(client, "develop.viewport", LAMP_POST)?;
    let before = client.screenshot("03-defringe-before")?;
    check(
        report(&before)["available"] == true && report(&before)["applied"] == false,
        "Defringe is available and starts off",
    )?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;
    let undo = before["inspect"]["history"]["undo"].clone();

    client.execute(
        "develop.defringe",
        json!({ "purple": AMOUNT, "green": AMOUNT }),
    )?;
    let on = client.screenshot("03-defringe-on")?;
    eprintln!(
        "defringe: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&on)
    );
    check(
        on["inspect"]["history"]["undo"] != undo,
        "develop.defringe is an undo step",
    )?;
    check(
        report(&on)["applied"] == true
            && number(&report(&on)["purple"]["amount"]) == Some(AMOUNT)
            && number(&report(&on)["green"]["amount"]) == Some(AMOUNT),
        &format!("ui.inspect reports Defringe: {}", report(&on)),
    )?;
    let [source, linear, spatial] = runs(&before);
    let [source_after, linear_after, spatial_after] = runs(&on);
    check(
        (source_after, linear_after) == (source, linear) && spatial_after > spatial,
        "Defringe re-runs the spatial stage and nothing before it",
    )?;
    let defringed = export_once(client, &dir.join("on"), EDGE)?;
    check(defringed != plain, "the export shows Defringe")?;

    client.execute(
        "develop.section",
        json!({ "section": "lens_defringe", "expanded": false }),
    )?;
    show_panel_row(client, "develop.section.lens_defringe")?;
    client.screenshot("03-defringe-collapsed")?;
    client.execute(
        "develop.section",
        json!({ "section": "lens", "expanded": false }),
    )?;
    let summary = client.call("ui.widgets", json!({ "contains": "develop.lens.summary" }))?;
    check(
        summary["widgets"].as_array().is_some_and(|widgets| {
            widgets.len() == 1
                && widgets[0]["label"]
                    .as_str()
                    .is_some_and(|label| label.contains("Defringe Purple 20, Green 20"))
        }),
        &format!("a collapsed Lens heading names Defringe: {summary}"),
    )?;

    client.execute("develop.defringe", json!({ "reset": true }))?;
    let again = export_once(client, &dir.join("restored"), EDGE)?;
    check(
        again == plain,
        "reset, the export is byte-identical to the one before",
    )?;
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!("defringe: Purple {AMOUNT}, Green {AMOUNT}, restored");
    Ok(())
}
