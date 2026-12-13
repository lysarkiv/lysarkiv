use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    presence(client, &demo.dir.join("presence"))
}

/// Texture and Clarity (#128) under Detail ▸ Presence: each re-runs only
/// the spatial stage and reaches the export, the detail preview shows
/// what they add, and back at 0 the export is byte-identical.
fn presence(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const TEXTURE: f64 = 80.0;
    const CLARITY: f64 = 70.0;
    const THRESHOLD: f64 = 100.0;
    const SIZE: f64 = 90.0;
    const PREVIEW_EDGE: &str = "1024";
    let texture = "detail.texture";
    let clarity = "detail.clarity";
    let threshold = "detail.texture_threshold";
    let size = "detail.clarity_size";
    show_panel_row(client, &format!("slider.{clarity}"))?;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    let controls = |shot: &Value| shot["inspect"]["controls"].clone();
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    let before = client.screenshot("03-presence-before")?;
    check(
        controls(&before)[texture].as_f64() == Some(0.0)
            && controls(&before)[clarity].as_f64() == Some(0.0),
        "Texture and Clarity start at 0",
    )?;
    let plain = export_once(client, &dir.join("before"), PREVIEW_EDGE)?;

    client.execute("develop.set", json!({ texture: TEXTURE }))?;
    let textured = client.screenshot("03-presence-texture")?;
    eprintln!(
        "texture: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&textured)
    );
    check(
        controls(&textured)[texture].as_f64() == Some(TEXTURE),
        "develop.set reaches Texture",
    )?;
    check(
        runs(&textured)[..2] == runs(&before)[..2] && runs(&textured)[2] > runs(&before)[2],
        "Texture re-runs the spatial stage and nothing before it",
    )?;
    let with_texture = export_once(client, &dir.join("texture"), PREVIEW_EDGE)?;
    check(with_texture != plain, "the export shows Texture")?;

    // Presence's Detail (#172, process 9): Texture ▸ Threshold under
    // Texture, Clarity ▸ Size under Clarity.
    client.execute(
        "develop.section",
        json!({ "section": "presence_detail", "expanded": true }),
    )?;
    show_panel_row(client, &format!("slider.{size}"))?;
    let opened = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("develop.set", json!({ threshold: THRESHOLD }))?;
    let gated = client.screenshot("03-presence-threshold")?;
    eprintln!(
        "threshold: stage runs {:?} -> {:?}",
        runs(&opened),
        runs(&gated)
    );
    check(
        controls(&gated)[threshold].as_f64() == Some(THRESHOLD),
        "develop.set reaches Texture Threshold",
    )?;
    check(
        runs(&gated)[..2] == runs(&opened)[..2] && runs(&gated)[2] > runs(&opened)[2],
        "Threshold re-runs the spatial stage and nothing before it",
    )?;
    let thresholded = export_once(client, &dir.join("threshold"), PREVIEW_EDGE)?;
    check(
        thresholded != with_texture,
        "the export shows Texture's Threshold",
    )?;
    client.execute("develop.set", json!({ threshold: 50.0 }))?;

    client.execute("develop.set", json!({ texture: 0.0 }))?;
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    let fit = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("develop.set", json!({ clarity: CLARITY }))?;
    let clear = client.screenshot("03-presence-clarity")?;
    eprintln!("clarity: stage runs {:?} -> {:?}", runs(&fit), runs(&clear));
    check(
        controls(&clear)[clarity].as_f64() == Some(CLARITY),
        "develop.set reaches Clarity",
    )?;
    check(
        runs(&clear)[..2] == runs(&fit)[..2] && runs(&clear)[2] > runs(&fit)[2],
        "Clarity re-runs the spatial stage and nothing before it",
    )?;
    let with_clarity = export_once(client, &dir.join("clarity"), PREVIEW_EDGE)?;
    check(with_clarity != plain, "the export shows Clarity")?;
    client.execute("develop.set", json!({ size: SIZE }))?;
    let sized = client.screenshot("03-presence-size")?;
    eprintln!("size: stage runs {:?} -> {:?}", runs(&clear), runs(&sized));
    check(
        controls(&sized)[size].as_f64() == Some(SIZE),
        "develop.set reaches Clarity Size",
    )?;
    check(
        runs(&sized)[..2] == runs(&clear)[..2] && runs(&sized)[2] > runs(&clear)[2],
        "Size re-runs the spatial stage and nothing before it",
    )?;
    let resized = export_once(client, &dir.join("size"), PREVIEW_EDGE)?;
    check(resized != with_clarity, "the export shows Clarity's Size")?;
    client.execute("develop.set", json!({ size: 50.0 }))?;
    let clear = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;

    let history = clear["inspect"]["history"]["undo"].clone();
    client.execute("view.detail_preview", json!({ "mode": "detail" }))?;
    let detail = client.screenshot("03-presence-detail")?;
    check(
        detail["inspect"]["detail_preview"] == "detail",
        "the viewport shows the detail Clarity adds",
    )?;
    check(
        detail["inspect"]["history"]["undo"] == history && controls(&detail) == controls(&clear),
        "the detail preview is not an edit",
    )?;
    client.execute("view.detail_preview", json!({ "mode": "off" }))?;

    client.execute("develop.set", json!({ clarity: 0.0 }))?;
    client.execute(
        "develop.section",
        json!({ "section": "presence_detail", "expanded": false }),
    )?;
    let again = export_once(client, &dir.join("restored"), PREVIEW_EDGE)?;
    check(
        again == plain,
        "back at 0 the export is byte-identical to the one before",
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!("presence: Texture {TEXTURE}, Clarity {CLARITY}, detail preview, restored");
    Ok(())
}
