use super::dynamic_range::DYNAMIC_RANGE_FIXTURE;
use super::*;

pub(super) fn prepare(
    context: &LaunchContext<'_>,
    only: bool,
) -> Result<Option<App>, Box<dyn Error>> {
    let Some((photos, _)) = context.reference else {
        return if only {
            Err("the Lightroom reference step needs the RAW fixtures, not --folder".into())
        } else {
            Ok(None)
        };
    };
    let _ = fs::remove_file(context.dir.join("control.json"));
    Ok(Some(context.launch(
        "app-lightroom-reference.log",
        &context.dir.join(REFERENCE_CATALOG),
        Some(photos),
    )?))
}

pub(super) fn run(
    app: &mut App,
    context: &LaunchContext<'_>,
    _steps: &Steps,
) -> Result<(), Box<dyn Error>> {
    let (_, catalog) = context
        .reference
        .expect("the reference launch has a catalog");
    lightroom_reference(app, context.dir, catalog)
}

/// The Lightroom reference step's catalog (#185).
const REFERENCE_CATALOG: &str = "lightroom-reference.lysarkiv";

/// A folder for the Lightroom reference step (#185): the X-Pro2's RAF as
/// `ferry.raf` and the K10D's PEF as `forest.pef`, and beside it a
/// synthetic Lightroom catalog of the two, `Old Photos.lrcat`, whose
/// `Old Photos Previews.lrdata` has a preview of ferry (its camera JPEG,
/// standing in for Lightroom's render) and none of forest, and ferry has
/// [`REFERENCE_DEVELOP`] (#319). Returns the photos' folder and the
/// catalog.
pub(in crate::control_demo) fn seed_lightroom_reference(
    folder: &Path,
    dir: &Path,
) -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    use lightroom_import::synthetic::{self, SyntheticPreview};

    let target = dir.join("lightroom-reference");
    let photos = target.join("Photos");
    fs::create_dir_all(&photos)?;
    let photos = photos.canonicalize()?;
    let ferry = photos.join("ferry.raf");
    fs::copy(folder.join(DYNAMIC_RANGE_FIXTURE), &ferry)?;
    fs::copy(
        folder.join("pentax-k10d-iso100.pef"),
        photos.join("forest.pef"),
    )?;
    let catalog = target.join("Old Photos.lrcat");
    synthetic::links_only(&catalog, &photos, &["ferry.raf", "forest.pef"])?;
    synthetic::add_develop(&catalog, 1, REFERENCE_DEVELOP, true, Some((6000, 4000)))?;
    let mut preview = SyntheticPreview::new(1, raw_loader::ExifOrientation::Normal, "sRGB", 1, 1);
    preview.image = raf_camera_jpeg(&fs::read(&ferry)?)?;
    // One file per level, as recent Lightroom versions write previews.
    preview.layout = synthetic::PreviewLayout::LevelFiles;
    synthetic::write_previews(&catalog, &[preview])?;
    eprintln!(
        "wrote {} with ferry.raf's preview and none of forest.pef",
        lightroom_import::previews_beside(&catalog).display()
    );
    Ok((photos, catalog))
}

/// Ferry's Lightroom develop in the reference step (#319): a little
/// exposure and contrast, a radial mask brightening the middle, a heal
/// spot, and an AI Sky mask, which is never carried (no AI). No crop, so
/// the ΔE against the uncropped camera JPEG stays meaningful.
const REFERENCE_DEVELOP: &str = r#"s = {
	ProcessVersion = "11.0",
	Exposure2012 = 0.1,
	Contrast2012 = 8,
	Shadows2012 = 15,
	CircularGradientBasedCorrections = {
		{
			What = "Correction",
			CorrectionName = "Middle",
			CorrectionAmount = 1,
			CorrectionActive = true,
			LocalExposure2012 = 0.1,
			CorrectionMasks = {
				{
					What = "Mask/CircularGradient",
					Left = 0.25,
					Right = 0.75,
					Top = 0.2,
					Bottom = 0.8,
					Angle = 0,
					Feather = 60,
					Flipped = true,
				},
			},
		},
	},
	RetouchInfo = {
		"centerX = 0.2, centerY = 0.3, radius = 0.01, sourceState = sourceSetExplicitly, sourceX = 0.24, sourceY = 0.3, spotType = heal",
	},
	MaskGroupBasedCorrections = {
		{
			What = "Correction",
			CorrectionName = "Sky",
			CorrectionAmount = 1,
			CorrectionActive = true,
			LocalExposure2012 = -0.3,
			CorrectionMasks = {
				{
					What = "Mask/Image",
					MaskSubType = 2,
					MaskName = "Sky 1",
				},
			},
		},
	},
}
"#;

/// A RAF's embedded camera JPEG: its offset and length are the big-endian
/// words at bytes 84 and 88 of the RAF header.
fn raf_camera_jpeg(raf: &[u8]) -> Result<image::RgbImage, Box<dyn Error>> {
    let word = |at: usize| -> Option<usize> {
        let bytes: [u8; 4] = raf.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(bytes) as usize)
    };
    let (offset, length) = word(84).zip(word(88)).ok_or("not a RAF")?;
    let jpeg = raf
        .get(offset..offset + length)
        .ok_or("the RAF's JPEG is out of range")?;
    Ok(image::load_from_memory(jpeg)?.to_rgb8())
}

/// The Lightroom reference (#185), in a fourth launch on
/// [`seed_lightroom_reference`]'s folder. `12-lightroom-previews.png`: the
/// dry run counts the photos Lightroom has a preview of and names forest,
/// which has none; the import links both. `12-reference.png`: O in Develop
/// (`view.reference`) shows ferry's Lightroom preview on the left, our
/// develop on the right, both inside the 13" window, from our cache: the
/// ΔE of the develop settings imported to ferry (#319) read it once;
/// `12-reference-missing.png`: forest says Lightroom never rendered it;
/// back on ferry the reference comes from our cache, and off again the
/// photo has the stage to itself. The Lightroom catalog and its previews
/// are byte-identical throughout.
fn lightroom_reference(app: &mut App, dir: &Path, catalog: &Path) -> Result<(), Box<dyn Error>> {
    let previews = lightroom_import::previews_beside(catalog);
    let untouched = (fs::read(catalog)?, tree_bytes(&previews)?);
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        settled["inspect"]["library"]["photos"] == 2,
        "the reference folder has its two photos",
    )?;
    let catalog_path = catalog.to_str().ok_or("the catalog path is not UTF-8")?;
    client.execute("lightroom.open", json!({ "path": catalog_path }))?;
    let shot = client.screenshot("12-lightroom-previews")?;
    let state = &shot["inspect"]["lightroom"];
    let notes = state["notes"].to_string();
    eprintln!(
        "lightroom reference: dry run: previews {}, {}",
        state["counts"]["Lightroom previews"], notes
    );
    check(
        state["counts"]["Lightroom previews"] == "1",
        "the dry run counts one photo with a Lightroom preview",
    )?;
    check(
        notes.contains("no preview of 1 photo") && notes.contains("forest.pef"),
        "the dry run names forest.pef, which has no Lightroom preview",
    )?;

    // Import develop settings (#319): ferry's develop, without its AI mask.
    client.execute("lightroom.develop", json!({ "import": true }))?;
    let deadline = Instant::now() + Duration::from_secs(60);
    while client.call("ui.inspect", json!({}))?["lightroom"]["busy"] == true {
        check(Instant::now() < deadline, "the develop settings are read")?;
        std::thread::sleep(Duration::from_millis(100));
    }
    let shot = client.screenshot("12-lightroom-develop")?;
    let develop = &shot["inspect"]["lightroom"]["develop"];
    let counts = &develop["counts"];
    eprintln!(
        "lightroom reference: develop: {}",
        serde_json::to_string(counts)?
    );
    check(
        counts["With settings"]["value"] == "1" && counts["Will import"]["value"] == "1",
        "the dry run brings ferry's develop",
    )?;
    check(
        counts["Carried"]["detail"]
            .as_str()
            .is_some_and(|carried| carried.contains("1 mask") && carried.contains("1 spot")),
        "the dry run carries ferry's radial mask and spot",
    )?;
    check(
        counts["Not carried"]["detail"]
            .as_str()
            .is_some_and(|line| line.contains("AI masks (never carried: no AI)")),
        "the dry run lists the AI mask as never carried",
    )?;
    check(
        develop["warning"] == false && develop["policy"] == 0,
        "by default only photos not edited here, without a warning",
    )?;
    let notes = shot["inspect"]["lightroom"]["notes"].to_string();
    check(
        notes.contains(
            "right after the import for a photo given develop settings whose original is \
             connected, to measure its ΔE",
        ),
        &format!("the dry run says the ΔE reads the previews: {notes}"),
    )?;
    client.check_labelled("the develop settings option")?;
    client.execute("lightroom.import", json!({}))?;
    let deadline = Instant::now() + Duration::from_secs(60);
    while client.call("ui.inspect", json!({}))?["lightroom"]["dialog_open"] == true {
        check(Instant::now() < deadline, "the import finishes")?;
        std::thread::sleep(Duration::from_millis(100));
    }
    // ΔE against Lightroom's preview, measured in the background.
    let started = Instant::now();
    let deadline = started + Duration::from_secs(120);
    let measured = loop {
        let inspect = client.call("ui.inspect", json!({}))?;
        if inspect["lightroom"]["delta_e"].is_null() {
            break inspect;
        }
        check(Instant::now() < deadline, "ΔE is measured")?;
        std::thread::sleep(Duration::from_millis(100));
    };
    let status = measured["library"]["status"].as_str().unwrap_or_default();
    eprintln!(
        "lightroom reference: {status} ({:.1} s)",
        started.elapsed().as_secs_f64()
    );
    check(
        status.starts_with("Imported develop settings: mean ΔE ") && status.contains("(1 photo)"),
        "the status says the mean ΔE against Lightroom's preview",
    )?;

    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("view.info", json!({ "shown": true }))?;
    let shot = client.screenshot("12-lightroom-develop-info")?;
    let lightroom_row = |inspect: &Value, label: &str| -> Option<String> {
        inspect["info"]["sections"]
            .as_array()?
            .iter()
            .find(|section| section["title"] == "Lightroom")?["rows"]
            .as_array()?
            .iter()
            .find(|row| row["label"] == label)?["value"]
            .as_str()
            .map(str::to_owned)
    };
    let info = &shot["inspect"];
    eprintln!(
        "lightroom reference: Info: Develop {:?}; Not carried {:?}; ΔE {:?}",
        lightroom_row(info, "Develop"),
        lightroom_row(info, "Not carried"),
        lightroom_row(info, "ΔE")
    );
    check(
        lightroom_row(info, "Develop").is_some_and(|develop| develop.contains("1 mask")),
        "Info says what came from Lightroom",
    )?;
    check(
        lightroom_row(info, "Not carried").as_deref() == Some("AI masks (never carried: no AI)"),
        "Info says the AI mask was not carried",
    )?;
    check(
        lightroom_row(info, "ΔE").is_some_and(|row| row.ends_with("against Lightroom's preview")),
        "Info has ferry's ΔE",
    )?;
    client.execute("view.info", json!({ "shown": false }))?;

    // Measuring the ΔE read ferry's Lightroom preview into our cache, once:
    // O shows it from there.
    let grid = client.call("ui.inspect", json!({}))?;
    let reference_row = |inspect: &Value| lightroom_row(inspect, "Reference");
    let row = reference_row(&grid);
    check(
        row.as_deref() == Some("Cached, 1920 × 1280 (O in Develop)"),
        &format!("Info reports ferry's Lightroom preview, cached by the ΔE: {row:?}"),
    )?;
    check(
        grid["reference"]["shown"] == false,
        "the reference is off by default",
    )?;
    client.execute("library.open", json!({}))?;
    let opened = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        opened["inspect"]["file"]
            .as_str()
            .is_some_and(|file| file.ends_with("ferry.raf")),
        "ferry.raf opens in Develop",
    )?;
    check(
        opened["inspect"]["reference"]["status"] == "off",
        "Develop shows one pane",
    )?;
    let started = Instant::now();
    client.execute("view.reference", json!({}))?;
    let shot = client.screenshot("12-reference")?;
    let reference = &shot["inspect"]["reference"];
    eprintln!(
        "lightroom reference: {} {}x{} level {} {} {}, extract {} ms, load {} ms (round trip {:.0} ms)",
        reference["source"],
        reference["width"],
        reference["height"],
        reference["level"],
        reference["color_profile"],
        reference["orientation"],
        reference["extract_ms"],
        reference["load_ms"],
        started.elapsed().as_secs_f64() * 1000.0,
    );
    check(
        reference["visible"] == true
            && reference["status"] == "shown"
            && reference["source"] == "cache"
            && reference["extracted"] == 0,
        &format!(
            "O shows ferry's Lightroom preview from our cache, not read again: \
             visible {}, status {}, source {}, extracted {}",
            reference["visible"], reference["status"], reference["source"], reference["extracted"]
        ),
    )?;
    check(
        reference["width"] == 1920 && reference["height"] == 1280,
        "the reference is Lightroom's largest level, 1920x1280",
    )?;
    let window = &shot["inspect"]["window"];
    let scale = number(&window["scale_factor"]).unwrap_or(1.0);
    let (width, height) = (
        number(&window["width"]).unwrap_or(0.0) / scale,
        number(&window["height"]).unwrap_or(0.0) / scale,
    );
    let rect = |client: &mut Client, id: &str| -> Result<(f64, f64, f64, f64), Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        let rect = found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id))
            .map(|widget| widget["rect"].clone())
            .ok_or_else(|| format!("no {id} in ui.widgets"))?;
        Ok((
            number(&rect["x"]).unwrap_or(-1.0),
            number(&rect["y"]).unwrap_or(-1.0),
            number(&rect["width"]).unwrap_or(0.0),
            number(&rect["height"]).unwrap_or(0.0),
        ))
    };
    let pane = rect(&mut client, "reference.pane")?;
    let develop = rect(&mut client, "develop.viewport")?;
    for (id, (x, y, w, h)) in [("reference.pane", pane), ("develop.viewport", develop)] {
        check(
            x >= 0.0 && y >= 0.0 && x + w <= width + 0.5 && y + h <= height + 0.5 && w > 300.0,
            &format!("{id} fits the {width:.0}x{height:.0} window"),
        )?;
    }
    check(
        pane.0 + pane.2 <= develop.0 + 0.5 && (pane.2 - develop.2).abs() < 1.0,
        "Lightroom on the left, ours on the right, the same size",
    )?;
    client.check_labelled("the Lightroom reference")?;

    client.execute("nav.step", json!({ "delta": 1 }))?;
    let shot = client.screenshot("12-reference-missing")?;
    let reference = &shot["inspect"]["reference"];
    check(
        reference["status"] == "none" && reference["reason"] == "not_rendered",
        "forest.pef has no Lightroom reference, and says why",
    )?;
    check(
        reference_row(&shot["inspect"]).as_deref()
            == Some("None: Lightroom never rendered a preview"),
        "Info reports forest.pef has no Lightroom preview",
    )?;
    client.execute("nav.step", json!({ "delta": -1 }))?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let reference = &back["inspect"]["reference"];
    check(
        reference["source"] == "cache" && reference["extracted"] == 0,
        &format!(
            "back on ferry, the reference comes from our cache: source {}, extracted {}",
            reference["source"], reference["extracted"]
        ),
    )?;
    client.execute("view.reference", json!({ "shown": false }))?;
    let off = client.call("ui.inspect", json!({}))?;
    check(
        off["reference"]["status"] == "off" && rect(&mut client, "reference.pane").is_err(),
        "off again, Develop has one pane",
    )?;
    check(
        (fs::read(catalog)?, tree_bytes(&previews)?) == untouched,
        "the Lightroom catalog and its previews are unchanged",
    )?;
    Ok(())
}
