use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    guided_perspective(client)
}

/// Guided perspective (#129): in the crop tool, the Guided button turns it
/// on and two guides drawn along the GFX fixture's Ferry Building clock
/// tower (whose edges are close to plumb already) solve a small Vertical
/// and straighten; the guides end up plumb, Done commits the values as
/// one "Crop" step with the guides kept (#136). Opening the tool again
/// shows them where they were drawn without solving or re-developing, and
/// a quarter turn carries them with the photo (Cancel drops it); undo takes
/// the step back so the steps after start from an uncorrected photo with no
/// guides. Other photos only check that guides solve.
fn guided_perspective(client: &mut Client) -> Result<(), Box<dyn Error>> {
    // The tower's left and right edges below the belfry, as fractions of
    // the oriented frame (measured on a render of the fixture).
    const TOWER: [((f64, f64), (f64, f64)); 2] = [
        ((0.4658, 0.6098), (0.4658, 0.3824)),
        ((0.5342, 0.6098), (0.5349, 0.3824)),
    ];
    let framing = client.call("ui.inspect", json!({}))?["framing"].clone();
    let file = client.call("ui.inspect", json!({}))?["file"].clone();
    let ferry = file
        .as_str()
        .is_some_and(|file| file.contains("gfx-50r-iso100"));
    let width = number(&framing["output"][0]).ok_or("no framing output")?;
    let height = number(&framing["output"][1]).ok_or("no framing output")?;
    check(
        framing["warped"] == false && framing["crop"] == json!([0.0, 0.0, 1.0, 1.0]),
        "the photo starts uncorrected and uncropped",
    )?;
    let history = client.call("ui.inspect", json!({}))?["history"].clone();
    client.execute("crop.toggle", json!({}))?;
    client.call("ui.click", json!({ "id": "crop.guided" }))?;
    let on = client.call("ui.inspect", json!({}))?;
    check(
        on["crop"]["guided"]["active"] == true,
        "the Guided button turns it on",
    )?;
    client.check_labelled("guided perspective")?;
    let canvas = client.call("ui.widgets", json!({ "contains": "crop.guided.canvas" }))?;
    let rect = &canvas["widgets"][0]["rect"];
    let (view_w, view_h) = (
        number(&rect["width"]).ok_or("no canvas width")?,
        number(&rect["height"]).ok_or("no canvas height")?,
    );
    // The tool fits the uncorrected photo in the canvas (#142); `ui.inspect`
    // says where, in the canvas's physical px.
    let view = &on["crop"]["view"];
    let photo = |index: usize| number(&view["photo_on_screen"][index]).ok_or("no photo rect");
    let (left, top, right, bottom) = (photo(0)?, photo(1)?, photo(2)?, photo(3)?);
    let viewport = (
        number(&view["viewport"][0]).ok_or("no viewport")?,
        number(&view["viewport"][1]).ok_or("no viewport")?,
    );
    let scale = number(&canvas["scale_factor"]).ok_or("no scale factor")?;
    check(
        (view_w * scale - viewport.0).abs() < 2.0 && (view_h * scale - viewport.1).abs() < 2.0,
        "the guides canvas covers the viewport",
    )?;
    let at = |(u, v): (f64, f64)| {
        (
            (left + u * (right - left)) / viewport.0,
            (top + v * (bottom - top)) / viewport.1,
        )
    };
    let guides = if ferry {
        TOWER
    } else {
        [((0.3, 0.8), (0.32, 0.2)), ((0.7, 0.8), (0.68, 0.2))]
    };
    for (from, to) in guides {
        let start = at(from);
        let end = at(to);
        client.call(
            "ui.drag",
            json!({
                "id": "crop.guided.canvas",
                "x": start.0,
                "y": start.1,
                "dx": (end.0 - start.0) * view_w,
                "dy": (end.1 - start.1) * view_h,
            }),
        )?;
    }
    let shot = client.screenshot("03-guided")?;
    let guided = shot["inspect"]["crop"]["guided"].clone();
    eprintln!("guided: {guided}");
    let drawn = guided["guides"].as_array().ok_or("no guides")?;
    check(
        drawn.len() == 2 && drawn.iter().all(|guide| guide["axis"] == "vertical"),
        "two vertical guides",
    )?;
    for (guide, (from, _)) in drawn.iter().zip(guides) {
        let x = number(&guide["start"][0]).ok_or("no guide start")?;
        check(
            (x / width - from.0).abs() < 0.005,
            "each guide is where it was drawn",
        )?;
    }
    check(
        guided["solved"]["vertical"] == true && guided["solved"]["consistent"] == true,
        "two verticals solve Vertical",
    )?;
    let vertical = number(&guided["perspective_vertical"]).ok_or("no Vertical")?;
    let straighten = number(&guided["straighten"]).ok_or("no straighten")?;
    if ferry {
        check(
            vertical.abs() < 10.0 && straighten.abs() < 1.0,
            "the tower is nearly plumb already",
        )?;
    } else {
        check(vertical < -5.0, "converging guides solve a keystone")?;
    }
    check(
        shot["inspect"]["history"] == history,
        "nothing is recorded until Done",
    )?;
    client.execute("crop.done", json!({}))?;
    let done = client.call("ui.inspect", json!({}))?;
    let warp = &done["framing"]["warp"];
    eprintln!("guided: Vertical {vertical:+.2}, straighten {straighten:+.3}°; committed {warp}");
    check(
        number(&warp[0]).is_some_and(|committed| (committed - vertical).abs() < 1e-3)
            && done["history"]["undo"] == "Undo Crop",
        "Done commits the solved values as one Crop step",
    )?;
    let kept = done["guides"]["guides"].clone();
    eprintln!("guided: kept {}", done["guides"]);
    let as_shot = kept.as_array().ok_or("no kept guides")?;
    check(
        as_shot.len() == 2 && as_shot.iter().all(|guide| guide["axis"] == "vertical"),
        "Done keeps the two guides with the edit",
    )?;
    for (guide, (from, to)) in as_shot.iter().zip(guides) {
        let end = |key: &str, index: usize| number(&guide[key][index]).unwrap_or(f64::NAN);
        check(
            (end("start", 0) - from.0).abs() < 0.005
                && (end("start", 1) - from.1).abs() < 0.005
                && (end("end", 0) - to.0).abs() < 0.005
                && (end("end", 1) - to.1).abs() < 0.005,
            "each guide is kept as shot where it was drawn",
        )?;
    }

    // Leaving the tool and opening it again shows the kept guides, as
    // they were and unsolved; nothing re-develops for them.
    client.execute("crop.toggle", json!({}))?;
    client.execute("crop.guided", json!({}))?;
    let restored = client.screenshot("03-guided-kept")?;
    let again = &restored["inspect"]["crop"]["guided"];
    eprintln!("guided again: {again}");
    check(
        again["active"] == true && again["kept"] == true && again["as_shot"] == kept,
        "opening the crop tool again restores the guides",
    )?;
    let near = |a: &Value, b: &Value, tolerance: f64| {
        number(a)
            .zip(number(b))
            .is_some_and(|(a, b)| (a - b).abs() < tolerance)
    };
    let same_guides = |a: &Value, b: &Value| {
        a.as_array().zip(b.as_array()).is_some_and(|(a, b)| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    a["axis"] == b["axis"]
                        && ["start", "end"].iter().all(|end| {
                            (0..2).all(|index| near(&a[end][index], &b[end][index], 0.05))
                        })
                })
        })
    };
    check(
        same_guides(&again["guides"], &guided["guides"]),
        "they are shown where they were drawn",
    )?;
    check(
        near(
            &again["perspective_vertical"],
            &guided["perspective_vertical"],
            1e-3,
        ) && near(&again["straighten"], &guided["straighten"], 1e-3),
        "restoring them solves nothing",
    )?;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    eprintln!(
        "guided: stage runs {:?} -> {:?}",
        runs(&shot),
        runs(&restored)
    );
    check(
        runs(&restored) == runs(&shot) && runs(&shot).iter().all(Option::is_some),
        "committing and restoring guides re-runs no develop stage",
    )?;

    // A quarter turn right carries them with the photo: level now, the
    // as-shot point (u, v) at (1 − v, u) of the turned frame.
    client.execute("crop.rotate", json!({ "clockwise": true }))?;
    let turned = client.screenshot("03-guided-turned")?;
    let turned = &turned["inspect"]["crop"]["guided"];
    eprintln!("guided turned: {turned}");
    let shown = turned["guides"].as_array().ok_or("no turned guides")?;
    check(
        shown.len() == 2
            && shown.iter().all(|guide| guide["axis"] == "horizontal")
            && turned["as_shot"] == kept
            && turned["kept"] == true,
        "a quarter turn keeps the guides, level on the turned photo",
    )?;
    for (guide, (from, _)) in shown.iter().zip(guides) {
        let x = number(&guide["start"][0]).ok_or("no guide start")?;
        let y = number(&guide["start"][1]).ok_or("no guide start")?;
        check(
            (x / height - (1.0 - from.1)).abs() < 0.005 && (y / width - from.0).abs() < 0.005,
            "each guide turns with the photo",
        )?;
    }
    client.execute("crop.cancel", json!({}))?;
    let cancelled = client.call("ui.inspect", json!({}))?;
    check(
        cancelled["guides"]["guides"] == kept && cancelled["history"] == done["history"],
        "Cancel drops the turn and keeps the guides",
    )?;

    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.inspect", json!({}))?;
    check(
        undone["framing"]["warped"] == false
            && undone["history"]["undo"] == history["undo"]
            && undone["history"]["redo"] == "Redo Crop",
        "undo takes the guided correction back",
    )?;
    check(
        undone["guides"]["guides"] == json!([]),
        "and the guides with it",
    )
}
