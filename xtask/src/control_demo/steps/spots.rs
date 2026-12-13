use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    spots(client, &demo.dir.join("spots"))
}

/// Spot removal (#131): three spots (two healed, one cloned) added by
/// command re-run the spot stage but never the RAW decode; the tool draws
/// them and the visualise mode shows edges without being exported; the
/// export changes inside the spots and not outside them; undo removes them
/// one at a time and, back at none, the export is byte-identical.
fn spots(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "1024";
    const RADIUS: f64 = 0.02;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["spots"], &runs["linear"]].map(|value| value.as_u64())
    };
    let listed = |shot: &Value| {
        shot["inspect"]["spots"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    // A zoom glides (#71) and `ui.inspect` reports the view mid-glide.
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let before = client.screenshot("03-spots-before")?;
    check(listed(&before).is_empty(), "the photo starts without spots")?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;

    client.execute("develop.spot.toggle", json!({}))?;
    let added = [
        json!({ "x": 0.3, "y": 0.4, "radius": RADIUS, "mode": "heal" }),
        json!({
            "x": 0.62, "y": 0.55, "source_x": 0.74, "source_y": 0.35,
            "radius": RADIUS, "mode": "clone",
        }),
        json!({
            "x": 0.45, "y": 0.72, "source_x": 0.52, "source_y": 0.72,
            "radius": RADIUS * 0.75, "mode": "heal", "feather": 0.8,
        }),
    ];
    for spot in &added {
        client.execute("develop.spot.add", spot.clone())?;
    }
    let after = client.screenshot("03-spots-after")?;
    let spots = listed(&after);
    eprintln!(
        "spots: stage runs {:?} -> {:?}; {}",
        runs(&before),
        runs(&after),
        after["inspect"]["spots"]
    );
    check(spots.len() == 3, "three spots were added")?;
    check(
        spots
            .iter()
            .map(|spot| spot["mode"].as_str())
            .collect::<Vec<_>>()
            == [Some("heal"), Some("clone"), Some("heal")],
        "two are healed and one cloned",
    )?;
    let auto = &spots[0];
    check(
        (auto["source_x"].as_f64(), auto["source_y"].as_f64())
            != (auto["x"].as_f64(), auto["y"].as_f64()),
        "the first spot's source was found around it",
    )?;
    check(
        after["inspect"]["history"]["undo"] == "Undo Add Spot",
        "each spot is one step",
    )?;
    let [source, blended, _] = runs(&before);
    let [source_after, blended_after, _] = runs(&after);
    check(
        source_after == source && blended_after > blended,
        "spots re-run the spot stage and never the RAW decode",
    )?;
    let tool = &after["inspect"]["spot_tool"];
    check(
        tool["on_screen"]
            .as_array()
            .is_some_and(|marks| marks.len() == 3)
            && tool["selected"] == 2,
        "the tool draws the three spots with the last selected",
    )?;
    client.check_labelled("the spot tool")?;

    client.execute("develop.spot.visualise", json!({ "enabled": true }))?;
    let visualised = client.screenshot("03-spots-visualise")?;
    check(
        visualised["inspect"]["spot_tool"]["visualise"]["enabled"] == true,
        "the visualise mode is on",
    )?;
    check(
        visualised["inspect"]["history"] == after["inspect"]["history"],
        "the visualise mode is not an edit",
    )?;
    let shown = export_once(client, &dir.join("visualised"), EDGE)?;
    client.execute("develop.spot.visualise", json!({ "enabled": false }))?;
    client.execute("develop.spot.done", json!({}))?;
    let done = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        done["inspect"]["spot_tool"].is_null() && listed(&done).len() == 3,
        "Done closes the tool and keeps the spots",
    )?;
    let healed = export_once(client, &dir.join("after"), EDGE)?;
    check(shown == healed, "the export never shows the visualise mode")?;

    // Inside the spots the export changed; well away from them (past
    // JPEG blocks and the sharpening's reach) it did not.
    let (inside, outside) = spot_difference(&plain, &healed, &spots)?;
    eprintln!("spots: export mean difference inside {inside:.2}, outside {outside:.3}");
    check(inside > 1.0, "the export changes inside the spots")?;
    check(outside < 0.05, "the export does not change outside them")?;

    for remaining in [2, 1, 0] {
        client.execute("develop.undo", json!({}))?;
        let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        check(
            listed(&undone).len() == remaining,
            &format!("undo leaves {remaining} spots"),
        )?;
    }
    let undone = export_once(client, &dir.join("undone"), EDGE)?;
    check(
        undone == plain,
        "with every spot undone the export is byte-identical to the one before",
    )?;
    eprintln!("spots: 3 added (heal, clone, heal), visualised, exported, undone");
    Ok(())
}

/// The mean absolute difference (0..255) of two exports inside the spots
/// and well outside them and their sources; `spots` as `ui.inspect` lists
/// them, with their place in the developed frame.
fn spot_difference(
    before: &[u8],
    after: &[u8],
    spots: &[Value],
) -> Result<(f64, f64), Box<dyn Error>> {
    let before = image::load_from_memory(before)?.to_rgb8();
    let after = image::load_from_memory(after)?.to_rgb8();
    check(
        before.dimensions() == after.dimensions(),
        "the exports have the same size",
    )?;
    let (width, height) = before.dimensions();
    let long = f64::from(width.max(height));
    let mut circles = Vec::new();
    for spot in spots {
        let output = &spot["output"];
        let at = |x: &str, y: &str| -> Result<(f64, f64), Box<dyn Error>> {
            Ok((
                output[x].as_f64().ok_or("a spot has no output place")? * f64::from(width),
                output[y].as_f64().ok_or("a spot has no output place")? * f64::from(height),
            ))
        };
        let radius = output["radius"].as_f64().ok_or("a spot has no radius")? * long;
        circles.push((at("x", "y")?, at("source_x", "source_y")?, radius));
    }
    // JPEG blocks (16 px with chroma subsampled) and sharpening reach past
    // a spot's edge.
    const MARGIN: f64 = 24.0;
    let (mut inside, mut inside_count) = (0.0, 0u64);
    let (mut outside, mut outside_count) = (0.0, 0u64);
    for (x, y, pixel) in before.enumerate_pixels() {
        let point = (f64::from(x) + 0.5, f64::from(y) + 0.5);
        let away = |centre: (f64, f64)| (point.0 - centre.0).hypot(point.1 - centre.1);
        let difference: f64 = pixel
            .0
            .iter()
            .zip(after.get_pixel(x, y).0)
            .map(|(a, b)| f64::from(a.abs_diff(b)))
            .sum::<f64>()
            / 3.0;
        if circles
            .iter()
            .any(|(centre, _, radius)| away(*centre) <= radius * 0.5)
        {
            inside += difference;
            inside_count += 1;
        } else if circles.iter().all(|(centre, source, radius)| {
            away(*centre) > radius + MARGIN && away(*source) > radius + MARGIN
        }) {
            outside += difference;
            outside_count += 1;
        }
    }
    check(
        inside_count > 0 && outside_count > 0,
        "the spots are in the export",
    )?;
    Ok((inside / inside_count as f64, outside / outside_count as f64))
}
