use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    lens_profile(client, &demo.dir.join("lens"), demo.folder)
}

/// Lens profile corrections (#92) on the first photo, the GFX 50R, whose
/// RAF embeds a distortion profile that process 7 corrects from import:
/// `03-lens-on.png` and `03-lens-off.png`. Develop ▸ Lens's checkbox turns
/// the correction off as one undo step and `develop.lens.profile` turns it
/// on again; both keep the output size and an outline with no pixel
/// outside the photo, and re-frame without re-running a develop stage
/// unless the file also has a lateral colour profile, which process 12
/// corrects in the mosaic (#167), so the photo re-develops. Exported
/// both ways, the corrected export lines up with the camera's own
/// (corrected) JPEG along the corners and the uncorrected one does not; on
/// again, the export is byte-identical to the first.
fn lens_profile(client: &mut Client, dir: &Path, folder: &Path) -> Result<(), Box<dyn Error>> {
    lens_profile_gated(client, dir, folder, &RAF_LENS).map(drop)
}

/// How a file's lens profile step is named and judged: its screenshots'
/// prefix, the corrected export's largest median corner misalignment
/// against the camera's JPEG (pixels at the 1024 px long edge) and how
/// many times smaller than the uncorrected one's it must be.
pub(super) struct LensGate {
    shots: &'static str,
    on_median: f64,
    improvement: f64,
}

/// Fujifilm's profile matches the camera's JPEG to a fraction of a pixel.
const RAF_LENS: LensGate = LensGate {
    shots: "03-lens",
    on_median: 0.5,
    improvement: 4.0,
};

/// Nikon's in-file polynomial (#274) on the Z 50's kit lens at 20 mm
/// leaves the native Z zooms' wide-end residual: against the camera's JPEG
/// the corners measure 2.0 px corrected and 5.2 px uncorrected at the
/// 1024 px long edge (about 11 and 28 px at full size), on both fixtures.
/// So the gate is looser than Fujifilm's.
pub(super) const NEF_LENS: LensGate = LensGate {
    shots: "03-nef-lens",
    on_median: 2.5,
    improvement: 2.0,
};

/// The exports with the profile on and off and the camera's JPEG, of a
/// photo whose profile [`lens_profile_gated`] checked.
type LensExports = (Vec<u8>, Vec<u8>, image::RgbImage);

/// [`lens_profile`] on the open photo, judged by `gate`; `None` when the
/// photo has no lens profile.
pub(super) fn lens_profile_gated(
    client: &mut Client,
    dir: &Path,
    folder: &Path,
    gate: &LensGate,
) -> Result<Option<LensExports>, Box<dyn Error>> {
    const CHECKBOX: &str = "develop.lens.profile";
    const PREVIEW_EDGE: &str = "1024";
    let inspect = client.call("ui.inspect", json!({}))?;
    let file = inspect["file"].as_str().unwrap_or_default().to_string();
    let lens = &inspect["lens"];
    eprintln!("lens: {file}: {lens}");
    if lens["has_profile"] != true {
        eprintln!("lens: {file} has no lens profile; skipping the profile step");
        return Ok(None);
    }
    check(
        lens["applied"] == true
            && lens["available"] == true
            && inspect["process_version"]
                .as_u64()
                .is_some_and(|process| process >= 7),
        "process 7 and later correct the file's lens profile from import",
    )?;
    // Lens starts collapsed (#204); its checkbox is its first row.
    client.execute(
        "develop.section",
        json!({ "section": "lens", "expanded": true }),
    )?;
    show_panel_row(client, "slider.geometry.distortion")?;
    let on = client.screenshot(&format!("{}-on", gate.shots))?;
    let framing = |shot: &Value| shot["inspect"]["framing"].clone();
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    check(
        framing(&on)["lens_profile"] == true
            && framing(&on)["warped"] == false
            && framing(&on)["outline_outside"] == 0,
        &format!("the profile alone frames the whole photo: {}", framing(&on)),
    )?;
    let corrected = export_once(client, &dir.join("on"), PREVIEW_EDGE)?;

    let history = on["inspect"]["history"]["undo"].clone();
    client.call("ui.click", json!({ "id": CHECKBOX }))?;
    let off = client.screenshot(&format!("{}-off", gate.shots))?;
    let unchanged = |a: &Value, b: &Value, key: &str| a[key] == b[key];
    check(
        off["inspect"]["lens"]["enabled"] == false && off["inspect"]["lens"]["applied"] == false,
        "a click on the checkbox turns the profile off",
    )?;
    check(
        off["inspect"]["history"]["undo"] != history,
        "turning the profile off is an undo step",
    )?;
    // From process 12 (#167) the profile also corrects lateral colour in
    // the mosaic, so where the file has that profile the photo re-develops;
    // otherwise the profile only re-frames.
    let chromatic = on["inspect"]["lens"]["chromatic"]["applied"] == true;
    check(
        off["inspect"]["lens"]["chromatic"]["applied"] == false,
        "off, no lateral colour correction is applied",
    )?;
    if chromatic {
        check(
            runs(&off) != runs(&on),
            "the profile's lateral colour correction re-develops the photo",
        )?;
    } else {
        check(
            runs(&off) == runs(&on),
            "the profile re-frames without re-running the develop stages",
        )?;
    }
    check(
        framing(&off)["lens_profile"] == false
            && unchanged(&framing(&off), &framing(&on), "output")
            && framing(&off)["outline_outside"] == 0,
        &format!(
            "off, the output size is unchanged: {} vs {}",
            framing(&off)["output"],
            framing(&on)["output"]
        ),
    )?;
    let plain = export_once(client, &dir.join("off"), PREVIEW_EDGE)?;
    check(plain != corrected, "the export shows the correction")?;

    // Along the corners, against the camera's JPEG.
    let camera = crate::alignment::camera_jpeg(&folder.join(&file))?;
    let shifts = |export: &[u8]| -> Result<Vec<f64>, Box<dyn Error>> {
        crate::alignment::corner_shifts(&image::load_from_memory(export)?.to_rgb8(), &camera)
    };
    let (with, without) = (shifts(&corrected)?, shifts(&plain)?);
    let median = crate::alignment::median;
    eprintln!(
        "lens: corner misalignment against the camera's JPEG at a {PREVIEW_EDGE} px long edge: \
         off median {:.2} px {without:.2?}, on median {:.2} px {with:.2?}",
        median(&without),
        median(&with)
    );
    check(
        median(&with) < gate.on_median && median(&with) * gate.improvement < median(&without),
        &format!(
            "the corrected export lines up with the camera's JPEG at the corners: \
             {:.2} px on vs {:.2} px off",
            median(&with),
            median(&without)
        ),
    )?;

    client.execute(CHECKBOX, json!({ "enabled": true }))?;
    let again = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        again["inspect"]["lens"]["applied"] == true && again["inspect"]["framing"] == framing(&on),
        &format!(
            "develop.lens.profile turns it on again: {}",
            again["inspect"]["lens"]
        ),
    )?;
    let restored = export_once(client, &dir.join("again"), PREVIEW_EDGE)?;
    check(
        restored == corrected,
        "on again, the export is byte-identical to the first",
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "lens", "expanded": false }),
    )?;
    Ok(Some((corrected, plain, camera)))
}

/// The ProRAW's grid tile (#291): the file has no embedded preview, so its
/// tile shows its developed look, rendered in the background, instead of
/// "No preview" (`03-tiers-proraw-grid.png`).
pub(super) fn developed_tile(client: &mut Client, file: &str) -> Result<(), Box<dyn Error>> {
    let started = Instant::now();
    loop {
        let current = client.call("ui.inspect", json!({}))?["library"]["current"].clone();
        if current["file"] == file && current["tile"]["shown"] == true {
            eprintln!(
                "tiers: {file}: thumbnail {}, tile {} after {} ms",
                current["thumbnail"],
                current["tile"],
                started.elapsed().as_millis()
            );
            check(
                current["thumbnail"].is_null() && current["tile"]["look"] == "developed",
                &format!("{file} has no embedded preview and its tile shows its developed look"),
            )?;
            break;
        }
        if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
            return Err(format!("{file}'s tile never showed a picture: {current}").into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    client.screenshot("03-tiers-proraw-grid")?;
    Ok(())
}
