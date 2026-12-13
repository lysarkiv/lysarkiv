use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    masks(client, &demo.dir.join("masks"))
}

/// Masked local adjustments (#198): a linear mask made by command darkens
/// the top of the picture in the view and the export, without re-running
/// the RAW decode or the linear stage (masks are in the final pass), and
/// leaves the bottom alone; undoing it gives the export byte for byte.
fn masks(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "1024";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"]].map(|value| value.as_u64())
    };
    let listed = |shot: &Value| {
        shot["inspect"]["masks"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let before = client.screenshot("03-masks-before")?;
    check(listed(&before).is_empty(), "the photo starts without masks")?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;

    client.execute(
        "develop.mask.add",
        json!({ "kind": "linear", "start_x": 0.5, "start_y": 0.0, "end_x": 0.5, "end_y": 0.5 }),
    )?;
    client.execute("develop.mask.set", json!({ "exposure": -1.5 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let after = client.screenshot("03-masks-after")?;
    let masks = listed(&after);
    eprintln!(
        "masks: stage runs {:?} -> {:?}; {}",
        runs(&before),
        runs(&after),
        after["inspect"]["masks"]
    );
    check(masks.len() == 1, "one mask was added")?;
    check(
        masks[0]["kind"] == "linear" && masks[0]["name"] == "Linear 1",
        "the mask is linear, named for its kind",
    )?;
    check(
        masks[0]["renders"] == true && masks[0]["edits"]["exposure"] == -1.5,
        "the mask renders its exposure",
    )?;
    check(
        after["inspect"]["history"]["undo"] == "Undo Mask Exposure",
        &format!(
            "the last step is the mask's exposure ({})",
            after["inspect"]["history"]["undo"]
        ),
    )?;
    check(
        runs(&before) == runs(&after),
        "a mask re-runs neither the RAW decode nor the linear stage",
    )?;
    let masked = export_once(client, &dir.join("after"), EDGE)?;
    let (top, bottom) = band_difference(&plain, &masked)?;
    eprintln!("masks: export mean darkening top {top:.2}, bottom {bottom:.3}");
    check(top > 5.0, "the export is darker at the top")?;
    check(
        bottom.abs() < 0.05,
        "the export does not change at the bottom",
    )?;

    client.execute("develop.mask.set", json!({ "temperature": 80 }))?;
    let warm = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        listed(&warm)[0]["edits"]["temperature"] == 80.0
            && warm["inspect"]["history"]["undo"] == "Undo Mask Temp",
        &format!(
            "the mask's Temp is one step ({})",
            warm["inspect"]["history"]["undo"]
        ),
    )?;
    let warmed = export_once(client, &dir.join("warmed"), EDGE)?;
    let (top, bottom) = band_change(&masked, &warmed, |[red, _, blue]| {
        f64::from(red) - f64::from(blue)
    })?;
    eprintln!(
        "masks: Temp 80 raises red against blue by {top:.2} at the top, {bottom:.3} at the bottom"
    );
    check(top > 3.0, "the mask's Temp warms the top of the export")?;
    check(
        bottom.abs() < 0.05,
        "the mask's Temp does not change the bottom",
    )?;

    // Local Texture and Clarity (#198 step 4) in the spatial stage: only
    // under the mask, re-running neither the decode nor the linear stage.
    client.execute("develop.mask.set", json!({ "texture": 80 }))?;
    client.execute("develop.mask.set", json!({ "clarity": 60 }))?;
    let detail = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        listed(&detail)[0]["edits"]["texture"] == 80.0
            && listed(&detail)[0]["edits"]["clarity"] == 60.0
            && detail["inspect"]["history"]["undo"] == "Undo Mask Clarity",
        &format!(
            "the mask's Texture and Clarity are a step each ({})",
            detail["inspect"]["history"]["undo"]
        ),
    )?;
    check(
        runs(&before) == runs(&detail),
        "local Texture and Clarity re-run neither the RAW decode nor the linear stage",
    )?;
    let detailed = export_once(client, &dir.join("detailed"), EDGE)?;
    let (top, bottom) = band_changed(&warmed, &detailed)?;
    eprintln!(
        "masks: Texture 80 and Clarity 60 change {:.1}% of the top's pixels, {:.2}% of the bottom's",
        top * 100.0,
        bottom * 100.0
    );
    check(top > 0.1, "the mask's Texture and Clarity reach the export")?;
    check(
        bottom < 0.001,
        "the mask's Texture and Clarity do not change the bottom",
    )?;

    for remaining in [1, 1, 1, 1, 0] {
        client.execute("develop.undo", json!({}))?;
        let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        check(
            listed(&undone).len() == remaining,
            &format!("undo leaves {remaining} masks"),
        )?;
    }
    let undone = export_once(client, &dir.join("undone"), EDGE)?;
    check(
        undone == plain,
        "with the mask undone the export is byte-identical to the one before",
    )?;
    eprintln!("masks: a linear mask added and set by command, exported, undone");
    Ok(())
}
