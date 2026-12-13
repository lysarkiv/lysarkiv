use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    sharpening(client, &demo.dir.join("sharpening"))
}

/// The sharpening controls (#127) at 100 %: Amount and Masking re-run only
/// the spatial stage, the mask preview is a view mode (not an edit, not in
/// the export), and back at the defaults the export is byte-identical.
fn sharpening(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const AMOUNT: f64 = 150.0;
    const MASKING: f64 = 80.0;
    const PREVIEW_EDGE: &str = "1024";
    let amount = "detail.sharpen_amount";
    let masking = "detail.sharpen_masking";
    show_panel_row(client, &format!("slider.{masking}"))?;
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    let before = client.screenshot("03-sharpen-before")?;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    let controls = |shot: &Value| shot["inspect"]["controls"].clone();
    check(
        controls(&before)[amount].as_f64() == Some(40.0)
            && controls(&before)[masking].as_f64() == Some(0.0),
        "sharpening starts at process 6's defaults",
    )?;
    check(
        before["inspect"]["detail_preview"] == "off",
        "the photo shows, not a preview",
    )?;
    let plain = export_once(client, &dir.join("before"), PREVIEW_EDGE)?;

    client.execute("develop.set", json!({ amount: AMOUNT }))?;
    let sharpened = client.screenshot("03-sharpen-amount")?;
    let [source, linear, spatial] = runs(&before);
    let [source_after, linear_after, spatial_after] = runs(&sharpened);
    eprintln!(
        "sharpen: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&sharpened)
    );
    check(
        controls(&sharpened)[amount].as_f64() == Some(AMOUNT),
        "develop.set reaches Amount",
    )?;
    check(
        (source_after, linear_after) == (source, linear) && spatial_after > spatial,
        "Amount re-runs the spatial stage and nothing before it",
    )?;
    let strong = export_once(client, &dir.join("amount"), PREVIEW_EDGE)?;
    check(strong != plain, "the export shows the sharpening")?;

    client.execute("develop.set", json!({ masking: MASKING }))?;
    let masked = client.screenshot("03-sharpen-masking")?;
    // Masking's effect is checked at full size by the tests: a small
    // export samples a level so coarse that its mask is all edges.
    check(
        runs(&masked)[..2] == runs(&before)[..2] && runs(&masked)[2] > runs(&sharpened)[2],
        "Masking re-runs the spatial stage and nothing before it",
    )?;
    let history = masked["inspect"]["history"]["undo"].clone();
    client.execute("view.detail_preview", json!({ "mode": "mask" }))?;
    let mask = client.screenshot("03-sharpen-mask")?;
    check(
        mask["inspect"]["detail_preview"] == "mask",
        "the viewport shows the edge mask",
    )?;
    check(
        mask["inspect"]["history"]["undo"] == history && controls(&mask) == controls(&masked),
        "the mask preview is not an edit",
    )?;
    check(
        mask["inspect"]["render"]["status"] == "settled",
        "the mask preview renders",
    )?;
    let previewed = export_once(client, &dir.join("mask"), PREVIEW_EDGE)?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("view.detail_preview", json!({ "mode": "off" }))?;
    let exported = export_once(client, &dir.join("masking"), PREVIEW_EDGE)?;
    check(
        previewed == exported,
        "the export is the photo, never the mask preview",
    )?;
    check(
        shown["inspect"]["detail_preview"] == "mask",
        "exporting leaves the preview on",
    )?;

    client.execute("develop.set", json!({ amount: 40.0, masking: 0.0 }))?;
    let again = export_once(client, &dir.join("restored"), PREVIEW_EDGE)?;
    check(
        again == plain,
        "back at the defaults the export is byte-identical to the one before",
    )?;
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!("sharpening: Amount {AMOUNT}, Masking {MASKING}, mask preview, restored");
    Ok(())
}
