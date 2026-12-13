use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    colour_mixer(client, &demo.dir.join("colour-mixer"))
}

/// The Colour Mixer and Calibration (#249): the Mixer disclosure opens
/// under Colour on the Red band; S shows every band's Saturation and the
/// target tool, armed, changes the bands under a drag on the photo as one
/// step (and by command at a point); Calibration's primaries and Shadows
/// Tint change the export; each re-runs only the final pass; undone, the
/// export is byte-identical to the one before.
fn colour_mixer(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "512";
    // Points on the photo, near the middle of the view, where a colour
    // is looked for.
    const POINTS: [(f64, f64); 9] = [
        (0.5, 0.5),
        (0.4, 0.4),
        (0.6, 0.4),
        (0.4, 0.6),
        (0.6, 0.6),
        (0.5, 0.35),
        (0.5, 0.65),
        (0.35, 0.5),
        (0.65, 0.5),
    ];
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
    let mixer = |shot: &Value| shot["inspect"]["color_mixer"].clone();
    let undo = |shot: &Value| {
        shot["inspect"]["history"]["undo"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    let settle =
        |client: &mut Client| client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }));

    show_panel_row(client, "slider.color.saturation")?;
    let before = settle(client)?;
    check(
        mixer(&before)["available"] == true && mixer(&before)["changed"] == "",
        "the photo starts with a neutral mixer",
    )?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;

    // On the Colour heading, above the fold once Saturation is shown on
    // 13" (sections B, #264).
    show_panel_row(client, "develop.section.color_mixer")?;
    client.call("ui.click", json!({ "id": "develop.section.color_mixer" }))?;
    show_panel_row(client, "slider.color_mixer.red_luminance")?;
    let opened = client.screenshot("03-mixer-red")?;
    check(
        mixer(&opened)["view"] == "red",
        "the Mixer opens on the Red band",
    )?;
    client.call(
        "ui.click",
        json!({ "id": "develop.color_mixer.channel.saturation" }),
    )?;
    client.call("ui.click", json!({ "id": "develop.color_mixer.target" }))?;
    show_panel_row(client, "slider.color_mixer.magenta_saturation")?;
    let armed = client.screenshot("03-mixer-target")?;
    check(
        mixer(&armed)["view"] == "saturation"
            && mixer(&armed)["target"]
                == json!({ "armed": true, "channel": "saturation", "dragging": false }),
        "S shows every band's Saturation and the target tool arms on it",
    )?;
    client.check_labelled("the Colour Mixer")?;

    // A drag up on a colour saturates its bands; a neutral spot is no step.
    let mut dragged = None;
    for (x, y) in POINTS {
        client.call(
            "ui.drag",
            json!({ "id": "develop.viewport", "x": x, "y": y, "dx": 0, "dy": -60 }),
        )?;
        let shot = settle(client)?;
        if undo(&shot) == "Undo Saturation (Target)" {
            dragged = Some(shot);
            break;
        }
    }
    let dragged = dragged.ok_or("no colour under the target tool near the middle")?;
    let target = client.screenshot("03-mixer-dragged")?;
    eprintln!(
        "colour mixer: target drag changed {}",
        mixer(&target)["changed"]
    );
    check(
        mixer(&target)["changed"] != "",
        "the drag changes the bands under the pointer",
    )?;
    check(
        only_final(&before, &dragged),
        "the Colour Mixer re-runs the final pass and nothing before it",
    )?;
    let saturated = export_once(client, &dir.join("target"), EDGE)?;
    check(saturated != plain, "the export follows the mixer")?;

    // By command at a point, Luminance down: one step.
    let mut lowered = None;
    for (x, y) in POINTS {
        let done = client.execute(
            "develop.color_mixer.target",
            json!({ "channel": "luminance", "x": x, "y": y, "amount": -30 }),
        );
        if done.is_ok() {
            lowered = Some(settle(client)?);
            break;
        }
    }
    let lowered = lowered.ok_or("no colour for the target command")?;
    check(
        undo(&lowered) == "Undo Luminance (Target)",
        &format!("the target command is one step ({})", undo(&lowered)),
    )?;
    client.execute("develop.color_mixer.target_cancel", json!({}))?;

    // Calibration, last in the panel.
    show_panel_row(client, "develop.section.calibration")?;
    client.call("ui.click", json!({ "id": "develop.section.calibration" }))?;
    client.execute(
        "develop.set",
        json!({
            "calibration.red_hue": 30,
            "calibration.blue_saturation": 40,
            "calibration.shadows_tint": -20,
        }),
    )?;
    show_panel_row(client, "slider.calibration.blue_saturation")?;
    let calibrated = client.screenshot("03-calibration")?;
    check(
        mixer(&calibrated)["calibration_changed"] == "Shadows, Red, Blue",
        &format!(
            "Calibration names what is changed ({})",
            mixer(&calibrated)["calibration_changed"]
        ),
    )?;
    check(
        only_final(&lowered, &calibrated),
        "Calibration re-runs only the final pass",
    )?;
    let shifted = export_once(client, &dir.join("calibration"), EDGE)?;
    check(shifted != saturated, "the export follows the calibration")?;

    for _ in 0..3 {
        client.execute("develop.undo", json!({}))?;
    }
    let undone = settle(client)?;
    check(
        undone["inspect"]["controls"] == before["inspect"]["controls"],
        "undo returns to the photo's settings",
    )?;
    let again = export_once(client, &dir.join("undone"), EDGE)?;
    check(
        again == plain,
        "undone, the export is byte-identical to the one before",
    )?;
    // By command, not by scrolling back up: with the Tone Curve between
    // them, the expanded mixer is far above the Calibration heading.
    for section in ["calibration", "color_mixer"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": false }),
        )?;
    }
    eprintln!("colour mixer: target drag, target command, calibration, undone");
    Ok(())
}
