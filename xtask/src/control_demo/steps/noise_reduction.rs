use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    noise_reduction(client, &demo.dir.join("noise-reduction"), demo.folder)
}

/// The public high-ISO fixture [`noise_reduction`] opens: the Canon EOS 5D
/// Mark II at ISO 800, the highest ISO among the pinned fixtures.
const PHOTO: &str = "canon-eos-5d-mark-ii-iso800.cr2";
/// Lifts the shadows so the fixture's noise shows at 1:1.
const PUSH_EV: f64 = 0.7;

/// Detail ▸ Noise Reduction (#321) on a high-ISO photo, in a folder of its
/// own (`noise-reduction/photos`): a new photo is on process 17 with the
/// six controls at their defaults (`03-noise-before.png`). Luminance 60
/// smooths the grain and re-runs only the spatial stage
/// (`03-noise-luminance.png`); the grey view shows what it smooths
/// (`03-noise-mask.png`, as Option/Alt-dragging a Luminance slider does)
/// and is not an edit or in the export; Colour 60 with Smoothness 80
/// (`03-noise-colour.png`) changes the export again, and undo goes back a
/// step at a time. Back at the defaults the export is byte-identical. The
/// folder the demo had open is opened again for the steps after this one.
fn noise_reduction(client: &mut Client, dir: &Path, folder: &Path) -> Result<(), Box<dyn Error>> {
    const LUMINANCE: &str = "detail.noise_luminance";
    const COLOUR: &str = "detail.noise_color";
    const SMOOTHNESS: &str = "detail.noise_color_smoothness";
    const DEFAULTS: [(&str, f64); 6] = [
        (LUMINANCE, 0.0),
        ("detail.noise_luminance_detail", 50.0),
        ("detail.noise_luminance_contrast", 0.0),
        (COLOUR, 25.0),
        ("detail.noise_color_detail", 50.0),
        (SMOOTHNESS, 50.0),
    ];
    const EDGE: &str = "1024";
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let photos = link_fixtures(&root.join(FIXTURES), &[PHOTO], &dir.join("photos"))?;
    let path_text = |path: &Path| -> Result<String, Box<dyn Error>> {
        Ok(path.to_str().ok_or("not UTF-8")?.to_owned())
    };
    let open = |client: &mut Client, path: &Path| -> Result<(), Box<dyn Error>> {
        if client.call("ui.inspect", json!({}))?["mode"] != "library" {
            client.execute("view.grid", json!({}))?;
        }
        client.execute("library.open_folder", json!({ "path": path_text(path)? }))?;
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            if library["scans"].as_array().is_some_and(Vec::is_empty)
                && library["photos"].as_u64().is_some_and(|photos| photos > 0)
            {
                return Ok(());
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!("timed out opening {}", path.display()).into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    let controls = |shot: &Value| shot["inspect"]["controls"].clone();

    let was_develop = client.call("ui.inspect", json!({}))?["mode"] == "develop";
    open(client, &photos)?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.open", json!({}))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("develop.set", json!({ "light.exposure": PUSH_EV }))?;
    // Noise Reduction starts collapsed (#321); its heading opens it.
    for section in ["sharpening", "noise_reduction"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": true }),
        )?;
    }
    show_panel_row(client, &format!("slider.{SMOOTHNESS}"))?;
    // The scroll leaves the pointer on the panel, over a sub-heading whose
    // hint would cover the rows.
    client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    let before = client.screenshot("03-noise-before")?;
    let inspect = &before["inspect"];
    eprintln!(
        "noise reduction: {} on process {}",
        inspect["file"], inspect["process_version"]
    );
    check(
        inspect["file"]
            .as_str()
            .is_some_and(|file| file.ends_with(PHOTO))
            && inspect["process_version"] == inspect["latest_process"],
        "the high-ISO photo opens on the latest process",
    )?;
    check(
        DEFAULTS
            .iter()
            .all(|(id, value)| controls(&before)[id].as_f64() == Some(*value)),
        "Noise Reduction starts at its defaults: Luminance off, Colour 25",
    )?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;

    client.execute("develop.set", json!({ LUMINANCE: 60.0 }))?;
    let smoothed = client.screenshot("03-noise-luminance")?;
    eprintln!(
        "noise reduction: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&smoothed)
    );
    check(
        runs(&smoothed)[..2] == runs(&before)[..2] && runs(&smoothed)[2] > runs(&before)[2],
        "Luminance re-runs the spatial stage and nothing before it",
    )?;
    let luminance = export_once(client, &dir.join("luminance"), EDGE)?;
    check(luminance != plain, "the export shows Luminance")?;

    let history = smoothed["inspect"]["history"]["undo"].clone();
    client.execute("view.detail_preview", json!({ "mode": "noise" }))?;
    let mask = client.screenshot("03-noise-mask")?;
    check(
        mask["inspect"]["detail_preview"] == "noise"
            && mask["inspect"]["render"]["status"] == "settled",
        "the viewport shows what Luminance smooths",
    )?;
    check(
        mask["inspect"]["history"]["undo"] == history && controls(&mask) == controls(&smoothed),
        "the grey view is not an edit",
    )?;
    let previewed = export_once(client, &dir.join("mask"), EDGE)?;
    check(
        previewed == luminance,
        "the export is the photo, never the grey view",
    )?;
    client.execute("view.detail_preview", json!({ "mode": "off" }))?;

    client.execute("develop.set", json!({ COLOUR: 60.0, SMOOTHNESS: 80.0 }))?;
    let colour = client.screenshot("03-noise-colour")?;
    check(
        controls(&colour)[COLOUR].as_f64() == Some(60.0)
            && controls(&colour)[SMOOTHNESS].as_f64() == Some(80.0),
        "develop.set reaches Colour and Smoothness",
    )?;
    let coloured = export_once(client, &dir.join("colour"), EDGE)?;
    check(coloured != luminance, "the export shows Colour")?;

    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undone["inspect"]["controls"][COLOUR].as_f64() == Some(25.0)
            && undone["inspect"]["controls"][LUMINANCE].as_f64() == Some(60.0),
        "undo takes Colour and Smoothness back in one step",
    )?;
    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        DEFAULTS
            .iter()
            .all(|(id, value)| undone["inspect"]["controls"][id].as_f64() == Some(*value)),
        "undo takes Luminance back to off",
    )?;
    let again = export_once(client, &dir.join("restored"), EDGE)?;
    check(
        again == plain,
        "back at the defaults the export is byte-identical to the one before",
    )?;
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.execute("view.grid", json!({}))?;
    open(client, folder)?;
    client.execute("library.select", json!({ "index": 0 }))?;
    if was_develop {
        client.execute("library.open", json!({}))?;
    }
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!("noise reduction: Luminance 60, grey view, Colour 60 / Smoothness 80, undone");
    Ok(())
}
