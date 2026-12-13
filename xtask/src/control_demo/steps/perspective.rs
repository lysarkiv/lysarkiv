use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    perspective(client, &demo.dir.join("perspective"))
}

/// Perspective and distortion (#121): a strong keystone and barrel
/// correction (`develop.set`, one step) re-frames without re-developing
/// (beyond the newly visible tiles of a finer level, when Fit zooms in),
/// the crop auto-fits so no corner shows anything but the photo, and the
/// export is the warped picture at the fitted crop's aspect, at a bounded
/// long edge (render-core's tests check the original size, #148). Back at
/// 0 the framing and the exported JPEG are exactly the ones before.
fn perspective(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const VERTICAL: f64 = -60.0;
    const DISTORTION: f64 = 40.0;
    const PREVIEW_EDGE: &str = "1024";
    let ids = ["geometry.perspective_vertical", "geometry.distortion"];
    // Lens starts collapsed (#204); `lens_profile` closes it again.
    client.execute(
        "develop.section",
        json!({ "section": "lens", "expanded": true }),
    )?;
    show_panel_row(client, &format!("slider.{}", ids[1]))?;
    let before = client.screenshot("03-perspective-before")?;
    let framing = |shot: &Value| shot["inspect"]["framing"].clone();
    let original = framing(&before);
    eprintln!("framing before: {original}");
    check(
        original["warped"] == false && original["outline_outside"] == 0,
        "the photo starts uncorrected",
    )?;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    // Every export is at a small size, which develops quickly even in a
    // debug build on a busy machine (#148).
    let plain = export_once(client, &dir.join("before"), PREVIEW_EDGE)?;

    let history = before["inspect"]["history"]["undo"].clone();
    client.execute(
        "develop.set",
        json!({ ids[0]: VERTICAL, ids[1]: DISTORTION }),
    )?;
    let after = client.screenshot("03-perspective")?;
    let warped = framing(&after);
    eprintln!(
        "framing V {VERTICAL:+} D {DISTORTION:+}: {warped}; stage runs {:?} -> {:?}",
        runs(&before),
        runs(&after)
    );
    let controls = &after["inspect"]["controls"];
    check(
        controls[ids[0]].as_f64() == Some(VERTICAL)
            && controls[ids[1]].as_f64() == Some(DISTORTION),
        "develop.set reaches the perspective and distortion sliders",
    )?;
    check(
        after["inspect"]["history"]["undo"] != history,
        "the correction is an undo step",
    )?;
    // Geometry is in no stage key: at the same level a correction only
    // re-frames. The fitted crop is smaller, so Fit zooms in, and may need
    // the next finer level (the GFX at 1314 px high: 0.252 -> 0.285, past
    // binned 1:4); then only that level's newly visible tiles develop.
    let view = |shot: &Value| shot["inspect"]["render"]["view"].clone();
    let (level_before, level_after) = (
        view(&before)["level"].clone(),
        view(&after)["level"].clone(),
    );
    if level_after == level_before {
        check(
            runs(&after) == runs(&before),
            "a correction re-frames without re-running the develop stages",
        )?;
    } else {
        let visible = view(&after)["visible_tiles"]
            .as_u64()
            .ok_or("no visible tiles")?;
        let grew =
            |index: usize| runs(&after)[index].unwrap_or(0) - runs(&before)[index].unwrap_or(0);
        check(
            grew(0) <= visible && grew(1) == 0 && grew(2) <= visible,
            &format!(
                "a correction that zooms Fit from {level_before} to {level_after} develops at most its {visible} visible tiles"
            ),
        )?;
    }
    check(
        warped["warped"] == true && warped["outline_outside"] == 0,
        "the crop auto-fits: every outline pixel has a source",
    )?;
    let size = |framing: &Value| -> Option<(u64, u64)> {
        Some((
            framing["output"][0].as_u64()?,
            framing["output"][1].as_u64()?,
        ))
    };
    let (Some((w0, h0)), Some((w1, h1))) = (size(&original), size(&warped)) else {
        return Err("the framing has no output size".into());
    };
    check(
        w1 < w0 && h1 < h0 && (w1 as f64 / h1 as f64 - w0 as f64 / h0 as f64).abs() < 0.01,
        "the fitted crop shrinks and keeps its aspect",
    )?;
    let corrected = export_once(client, &dir.join("warped"), PREVIEW_EDGE)?;
    check(corrected != plain, "the export shows the correction")?;
    // The export at the bounded size is the fitted crop scaled to it, as
    // render-core rounds (#148): a debug build exports the warped original
    // size too slowly under load, and render-core's tests check that size.
    let decoded = image::load_from_memory(&corrected)?.to_rgb8();
    let edge: u64 = PREVIEW_EDGE.parse()?;
    let long = w1.max(h1);
    let fitted = |side: u64| ((side * edge + long / 2) / long).max(1);
    let expected = if long > edge {
        (fitted(w1), fitted(h1))
    } else {
        (w1, h1)
    };
    check(
        (u64::from(decoded.width()), u64::from(decoded.height())) == expected,
        &format!(
            "the export is the fitted crop at a {edge} px long edge: {}x{} vs {}x{} (from {w1}x{h1})",
            decoded.width(),
            decoded.height(),
            expected.0,
            expected.1
        ),
    )?;
    let (w, h) = (decoded.width(), decoded.height());
    for (x0, y0) in [(0, 0), (w - 4, 0), (0, h - 4), (w - 4, h - 4)] {
        let fill = (x0..x0 + 4)
            .flat_map(|x| (y0..y0 + 4).map(move |y| (x, y)))
            .all(|(x, y)| {
                decoded
                    .get_pixel(x, y)
                    .0
                    .iter()
                    .all(|&channel| channel <= 3)
            });
        check(
            !fill,
            &format!("the export's corner at {x0},{y0} is photo, not fill"),
        )?;
    }

    client.execute("develop.set", json!({ ids[0]: 0.0, ids[1]: 0.0 }))?;
    let restored = client.screenshot("03-perspective-restored")?;
    check(
        framing(&restored) == original,
        &format!(
            "back at 0 the framing is exactly the original: {}",
            framing(&restored)
        ),
    )?;
    check(
        runs(&restored) == runs(&after),
        "back at 0 nothing develops again",
    )?;
    let again = export_once(client, &dir.join("restored"), PREVIEW_EDGE)?;
    check(
        again == plain,
        "back at 0 the export is byte-identical to the one before",
    )?;
    eprintln!(
        "perspective: {w0}x{h0} -> {w1}x{h1} at V {VERTICAL:+} D {DISTORTION:+}, back to {w0}x{h0}"
    );
    Ok(())
}
