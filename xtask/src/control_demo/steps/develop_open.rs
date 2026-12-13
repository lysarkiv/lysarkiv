use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    client.execute("library.open", json!({}))?;
    let opened = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let render = &opened["inspect"]["render"];
    eprintln!(
        "opened {} in {} ms on {}; first frame {} ms",
        opened["inspect"]["file"],
        opened["settle_ms"],
        render["adapter"],
        render["timings"]["first_frame_ms"],
    );
    check(
        opened["inspect"]["mode"] == "develop",
        "the photo opens in Develop",
    )?;
    let started = Instant::now();
    client.execute(
        "develop.set",
        json!({ "light.exposure": EXPOSURE, "light.contrast": CONTRAST }),
    )?;
    let edited = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let edit_ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "exposure {EXPOSURE:+} EV, contrast {CONTRAST:+} settled in {} ms (round trip {edit_ms:.0} ms)",
        edited["settle_ms"]
    );

    // The zoom bar's buttons have widget ids: click "1:2" and back to "Fit"
    // by id, as a person would, to show pointer input reaching the real UI.
    let half = client.click_button("1:2")?;
    eprintln!("clicked {half}: zoom {:.3}", half_zoom(client)?);
    let fit = client.click_button("Fit")?;
    let view = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let fit_zoom = number(&view["inspect"]["render"]["view"]["zoom"]).ok_or("no zoom")?;
    eprintln!("clicked {fit}: zoom {fit_zoom:.3}");
    check(fit_zoom < 0.5, "Fit zooms out from 1:2")?;
    scroll_pans(client, "develop.viewport", None)?;
    zoom_glides(client)?;
    let slider = client.call("ui.widgets", json!({ "contains": "slider.light.exposure" }))?;
    check(
        slider["widgets"]
            .as_array()
            .is_some_and(|widgets| widgets.len() == 1),
        "the exposure slider has a widget id",
    )?;
    client.check_labelled("Develop")?;

    let shot = client.screenshot("03-develop")?;
    let inspect = &shot["inspect"];
    let render = &inspect["render"];
    eprintln!(
        "render: {} on {}; decode {} ms, draft {} ms, fit {} ms, first frame {} ms; frames {} (mean {} ms), offscreen {}; window visible: {}",
        render["status"],
        render["adapter"],
        render["timings"]["decode_ms"],
        render["timings"]["draft_ready_ms"],
        render["timings"]["fit_ready_ms"],
        render["timings"]["first_frame_ms"],
        inspect["frames"]["rendered"]["count"],
        inspect["frames"]["rendered"]["mean_ms"],
        inspect["frames"]["offscreen"],
        inspect["window"]["visible"],
    );
    check(render["renderer"] == "gpu", "the GPU renderer runs")?;
    check(render["status"] == "settled", "the render settled")?;
    check(
        render["view"]["quality"] == "settled",
        "the settled frame is on screen",
    )?;
    check(
        inspect["controls"]["light.exposure"].as_f64() == Some(EXPOSURE)
            && inspect["controls"]["light.contrast"].as_f64() == Some(CONTRAST),
        "exposure is +1 EV and contrast +20",
    )?;
    check(
        inspect["library"]["culling"]["flag"] == "pick",
        "Develop shows the open photo's culling",
    )?;
    // #344: no chip once the photo shows; the summary is in ui.inspect.
    check(
        inspect["status"] == "",
        "no status chip on the shown photo",
    )?;
    check(
        inspect["edit_summary"]
            .as_str()
            .is_some_and(|summary| summary.contains("Exposure")),
        "ui.inspect keeps the edit summary",
    )?;
    check(
        number(&render["timings"]["first_frame_ms"]).is_some_and(|ms| ms > 0.0),
        "the first frame time is reported",
    )?;
    check(
        number(&inspect["frames"]["rendered"]["count"]).is_some_and(|count| count > 0.0),
        "frames were rendered",
    )?;
    check(
        number(&shot["settle_ms"]).is_some_and(|ms| ms < SETTLE_TIMEOUT_MS as f64),
        "the screenshot settled within its timeout",
    )?;
    Ok(())
}

/// A two-finger drag over `viewport` at 100 % pans without zooming, the
/// image moving with the fingers (#119); while comparing, the linked pane
/// follows. Returns to Fit afterwards.
pub(super) fn scroll_pans(
    client: &mut Client,
    viewport: &str,
    screenshot: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let views = |inspect: &Value| inspect["views"].as_array().cloned().unwrap_or_default();
    let center = |view: &Value| Some((view["center"][0].as_f64()?, view["center"][1].as_f64()?));
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    let before = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let start = center(&views(&before["inspect"])[0]).ok_or("no view")?;
    // Fingers up and to the left: the image follows them, so the view
    // moves right and down over it.
    client.call(
        "ui.scroll",
        json!({ "id": viewport, "dx": -120, "dy": -80 }),
    )?;
    let after = match screenshot {
        Some(name) => client.screenshot(name)?,
        None => client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?,
    };
    let panes = views(&after["inspect"]);
    let end = center(&panes[0]).ok_or("no view")?;
    eprintln!("scrolled {viewport}: centre {start:.3?} -> {end:.3?}");
    check(panes[0]["zoom"] == 1.0, "scrolling never zooms")?;
    check(
        end.0 > start.0 && end.1 > start.1,
        "a two-finger drag pans with the fingers",
    )?;
    if after["inspect"]["mode"] == "compare" && after["inspect"]["compare"]["linked"] == true {
        let other = center(&panes[1]).ok_or("no candidate view")?;
        check(
            (other.0 - end.0).abs() < 1e-6 && (other.1 - end.1).abs() < 1e-6,
            "the linked pane pans with it",
        )?;
    }
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    Ok(())
}

/// The longest a frame's composition may take while a zoom glides (#71):
/// within one 60 Hz refresh, the pump's interval, even on a busy machine.
const GLIDE_COMPOSE_BUDGET_MS: f64 = 16.7;
/// The window frames' mean time while gliding, when the window draws.
const GLIDE_FRAME_BUDGET_MS: f64 = 33.4;

/// Z glides between Fit and 100 % (#71) through views in between, sampled
/// from `ui.inspect` while it moves, unless Reduce Motion is on. With the
/// tiles of both ends resident, a round trip runs only the final pass per
/// frame: no source, linear or spatial stage; and every composition and
/// the window's frames stay within budget.
fn zoom_glides(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let settle =
        |client: &mut Client| client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }));
    let start = settle(client)?;
    let motion = start["inspect"]["motion"].clone();
    let glide_ms = number(&motion["zoom_ease_ms"]).ok_or("no motion")?;
    eprintln!(
        "zoom glide: {glide_ms} ms (reduce motion {})",
        motion["reduced"]
    );
    check(
        motion["reduced"] == true || (150.0..=250.0).contains(&glide_ms),
        "zooms glide for 150-250 ms unless Reduce Motion is on",
    )?;
    let fit_zoom = number(&start["inspect"]["views"][0]["zoom"]).ok_or("no zoom")?;
    // Warm both ends: their tiles and stage outputs become resident.
    client.execute("view.toggle_zoom", json!({}))?;
    settle(client)?;
    client.execute("view.toggle_zoom", json!({}))?;
    let before = settle(client)?;

    let runs = |inspect: &Value| {
        let runs = &inspect["render"]["stage_runs"];
        ["source", "linear", "spatial", "final"].map(|stage| runs[stage].as_u64().unwrap_or(0))
    };
    // The window's own frames: all Slint frames less the offscreen
    // captures, which render in software.
    let frames = |inspect: &Value| {
        let frames = &inspect["frames"];
        let count = number(&frames["rendered"]["count"]).unwrap_or(0.0);
        let total = count * number(&frames["rendered"]["mean_ms"]).unwrap_or(0.0);
        (
            number(&frames["window"]).unwrap_or(0.0),
            total - number(&frames["offscreen_total_ms"]).unwrap_or(0.0),
        )
    };
    let (runs_before, frames_before) = (runs(&before["inspect"]), frames(&before["inspect"]));
    let mut between = Vec::new();
    let mut compose_ms: Vec<f64> = Vec::new();
    for _ in 0..2 {
        client.execute("view.toggle_zoom", json!({}))?;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs_f64(glide_ms / 1000.0 * 1.5) {
            let inspect = client.call("ui.inspect", json!({}))?;
            let view = &inspect["render"]["view"];
            if let Some(ms) = number(&view["compose_cpu_ms"]) {
                compose_ms.push(ms);
            }
            if let Some(zoom) = number(&view["zoom"])
                && zoom > fit_zoom + 1e-9
                && zoom < 1.0 - 1e-9
            {
                between.push(zoom);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let landed = settle(client)?;
        compose_ms.extend(number(
            &landed["inspect"]["render"]["view"]["compose_cpu_ms"],
        ));
    }
    let after = settle(client)?;
    let runs_after = runs(&after["inspect"]);
    let frames_after = frames(&after["inspect"]);
    let window_frames = frames_after.0 - frames_before.0;
    let window_mean =
        (window_frames > 0.0).then(|| (frames_after.1 - frames_before.1) / window_frames);
    let worst_compose = compose_ms.iter().copied().fold(0.0, f64::max);
    eprintln!(
        "zoom round trip: {} views in between sampled, compose max {worst_compose:.2} ms over {} samples, {window_frames} window frames (mean {window_mean:.2?} ms); stage runs {runs_before:?} -> {runs_after:?}",
        between.len(),
        compose_ms.len(),
    );
    check(
        number(&after["inspect"]["views"][0]["zoom"]) == Some(fit_zoom),
        "the round trip lands back at Fit",
    )?;
    check(
        runs_after[..3] == runs_before[..3],
        "a glide runs no source, linear or spatial stage per frame",
    )?;
    check(
        runs_after[3] > runs_before[3],
        "a glide composes frames (the final pass)",
    )?;
    check(
        !compose_ms.is_empty() && worst_compose <= GLIDE_COMPOSE_BUDGET_MS,
        "every composition while gliding fits in a frame",
    )?;
    check(
        window_mean.is_none_or(|mean| mean <= GLIDE_FRAME_BUDGET_MS),
        "the window's frames stay within budget while gliding",
    )?;
    if motion["reduced"] == true {
        check(between.is_empty(), "Reduce Motion jumps")?;
    }
    Ok(())
}
