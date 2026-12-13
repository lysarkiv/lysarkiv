use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    clipping(client, &demo.dir.join("clipping"))
}

/// The histogram and the clipping overlay (#144) at Fit: an exposure
/// change recounts the shown frame without re-running source, linear or
/// spatial; the overlay is a view mode (not an edit, not in the export, not
/// in the histogram); the triangles toggle and hover-preview their side.
fn clipping(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const BRIGHT: f64 = 3.0;
    const EDGE: &str = "1024";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    let shown = |shot: &Value, side: &str| shot["inspect"]["clipping"]["shown"][side] == true;
    let histogram = client.screenshot("03-histogram")?;
    let counts = &histogram["inspect"]["histogram"];
    eprintln!(
        "histogram: {} px, means {}, highlights {}, shadows {}",
        counts["pixels"], counts["means"], counts["highlights"], counts["shadows"]
    );
    check(
        number(&counts["pixels"]).is_some_and(|pixels| pixels > 0.0),
        "the histogram counts the shown photo",
    )?;
    check(
        !shown(&histogram, "highlights") && !shown(&histogram, "shadows"),
        "the clipping overlay starts off",
    )?;

    client.execute("develop.set", json!({ "light.exposure": BRIGHT }))?;
    let clipped = client.screenshot("03-histogram-clipped")?;
    let counts = clipped["inspect"]["histogram"].clone();
    eprintln!(
        "exposure {BRIGHT:+}: highlights {}, stage runs {:?} -> {:?}",
        counts["highlights"],
        runs(&histogram),
        runs(&clipped)
    );
    check(
        counts["serial"] != histogram["inspect"]["histogram"]["serial"],
        "the histogram follows the edit",
    )?;
    let clipping = |counts: &Value| {
        counts["highlights"]["counts"]
            .as_array()
            .map_or(0, |counts| {
                counts.iter().filter_map(Value::as_u64).sum::<u64>()
            })
    };
    check(
        clipping(&counts) > 10 * clipping(&histogram["inspect"]["histogram"]).max(1)
            && counts["highlights"]["channels"]
                .as_array()
                .is_some_and(|channels| !channels.is_empty()),
        "exposure +3 clips the highlights",
    )?;
    check(
        runs(&clipped) == runs(&histogram),
        "an exposure change re-runs no source, linear or spatial stage",
    )?;

    let history = clipped["inspect"]["history"]["undo"].clone();
    client.execute("view.clipping", json!({}))?;
    let overlay = client.screenshot("03-clipping")?;
    check(
        shown(&overlay, "highlights") && shown(&overlay, "shadows"),
        "view.clipping (J) shows both sides",
    )?;
    check(
        overlay["inspect"]["history"]["undo"] == history
            && overlay["inspect"]["controls"] == clipped["inspect"]["controls"],
        "the overlay is not an edit",
    )?;
    check(
        overlay["inspect"]["histogram"]["bins"] == counts["bins"],
        "the overlay leaves the histogram alone",
    )?;
    check(
        runs(&overlay) == runs(&histogram),
        "the overlay re-runs no source, linear or spatial stage",
    )?;
    // Exporting may change the viewport's size, and so what the histogram
    // counts: the histogram is compared above, before any export.
    let marked = export_once(client, &dir.join("overlay"), EDGE)?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        shown(&settled, "highlights"),
        "exporting leaves the overlay on",
    )?;
    client.execute("view.clipping", json!({ "shown": false }))?;
    let plain = export_once(client, &dir.join("plain"), EDGE)?;
    check(
        marked == plain,
        "the export is the photo, never the overlay",
    )?;

    client.call("ui.hover", json!({ "id": "develop.histogram.shadows" }))?;
    let hovered = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        shown(&hovered, "shadows") && !shown(&hovered, "highlights"),
        "hovering the shadows triangle shows the shadows only",
    )?;
    client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
    let left = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        !shown(&left, "shadows"),
        "leaving the triangle hides the shadows again",
    )?;
    client.call("ui.click", json!({ "id": "develop.histogram.highlights" }))?;
    client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
    let toggled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        toggled["inspect"]["clipping"]["shown"] == json!({ "highlights": true, "shadows": false }),
        "a click on the highlights triangle shows the highlights",
    )?;
    client.execute("view.clipping", json!({ "shown": false }))?;
    client.execute("develop.set", json!({ "light.exposure": EXPOSURE }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!("clipping: histogram, exposure {BRIGHT:+}, overlay, hover and click");
    Ok(())
}
