use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    let photos = demo.photos;
    let name = demo.outdated.expect("the demo has an outdated photo");
    let dir = demo.dir;
    update_process(client, photos, name)?;
    if photos >= 3 {
        presence_on_older_process(client, photos, &dir.join("presence-process-7"))?;
    }
    Ok(())
}

/// Saves an edit (+0.5 EV, contrast +30) under process 2 for the last
/// photo in `folder` into the demo's new `catalog`, as an older version of
/// the app would have (#140); returns its file name. With three photos or
/// more, the middle one gets Texture 60 and Clarity 50 under process 7
/// (#172).
pub(in crate::control_demo) fn seed_outdated(
    folder: &Path,
    catalog: &Path,
) -> Result<String, Box<dyn Error>> {
    use catalog_sqlite::EditCatalog;
    use develop_settings::{ControlId, DevelopSettings, EditDocument, EditHistory, control};

    let mut photos: Vec<PathBuf> = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    photos.retain(|path| raw_loader::formats::is_raw_path(path));
    photos.sort();
    let path = photos.last().ok_or("the fixtures have no photo")?;
    let mut document = EditDocument::new(
        DevelopSettings {
            process_version: ProcessVersion::V2,
            ..DevelopSettings::default()
        },
        EditHistory::default(),
    );
    for (id, value) in [(ControlId::EXPOSURE, 0.5), (ControlId::CONTRAST, 30.0)] {
        let spec = control(id.as_str()).ok_or("no such control")?;
        document.preview(spec, value)?;
        document.commit_control(spec);
    }
    let mut edits = EditCatalog::open(catalog)?;
    let photo = edits.photo_for_source(path)?;
    edits.save(&photo, &document)?;
    // The middle photo has Texture and Clarity under process 7 (#172).
    if let [_, middle, _, ..] = photos.as_slice() {
        let mut document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V7,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        );
        for (id, value) in [(ControlId::TEXTURE, 60.0), (ControlId::CLARITY, 50.0)] {
            let spec = control(id.as_str()).ok_or("no such control")?;
            document.preview(spec, value)?;
            document.commit_control(spec);
        }
        let photo = edits.photo_for_source(middle)?;
        edits.save(&photo, &document)?;
        eprintln!("seeded {} at process 7", middle.display());
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the fixture's name is not UTF-8")?;
    eprintln!("seeded {name} at process 2");
    Ok(name.to_string())
}

/// Presence's Detail before process 9 (#172): the photo with Texture and
/// Clarity under process 7 opens with Texture ▸ Threshold and Clarity ▸
/// Size greyed out beneath its live Texture and Clarity and one Update
/// button, on the Noise Reduction heading below, which needs process 17
/// (#321) (`03-presence-process-7.png`); a Threshold
/// and Size stored under process 7 leave its export byte-identical, and
/// Update enables them and changes the export (the noise gate and Lee
/// signal). Undo returns to process 7.
fn presence_on_older_process(
    client: &mut Client,
    photos: u64,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    const THRESHOLD: &str = "detail.texture_threshold";
    const SIZE: &str = "detail.clarity_size";
    const BUTTON: &str = "develop.update_process";
    const PREVIEW_EDGE: &str = "1024";
    let latest = ProcessVersion::LATEST.number();
    let widgets = |client: &mut Client, id: &str| -> Result<Vec<Value>, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        Ok(found["widgets"]
            .as_array()
            .map(|widgets| {
                widgets
                    .iter()
                    .filter(|widget| widget["id"] == id)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default())
    };
    let enabled = |client: &mut Client, id: &str| -> Result<bool, Box<dyn Error>> {
        let found = widgets(client, &format!("slider.{id}"))?;
        let widget = found.first().ok_or_else(|| format!("no slider.{id}"))?;
        Ok(widget["enabled"] != false)
    };
    to_grid(client)?;
    let mut found = false;
    for index in 0..photos {
        client.execute("library.select", json!({ "index": index }))?;
        if client.call("ui.inspect", json!({}))?["process_version"] == 7 {
            found = true;
            break;
        }
    }
    check(found, "the Library reports the seeded photo's process 7")?;
    client.execute("library.open", json!({}))?;
    client.execute(
        "develop.section",
        json!({ "section": "presence_detail", "expanded": true }),
    )?;
    show_panel_row(client, &format!("slider.{SIZE}"))?;
    let old = client.screenshot("03-presence-process-7")?;
    let controls = old["inspect"]["controls"].clone();
    check(
        old["inspect"]["process_version"] == 7
            && controls["detail.texture"].as_f64() == Some(60.0)
            && controls["detail.clarity"].as_f64() == Some(50.0),
        "the seeded Texture and Clarity show under process 7",
    )?;
    check(
        enabled(client, "detail.texture")?
            && enabled(client, "detail.clarity")?
            && !enabled(client, THRESHOLD)?
            && !enabled(client, SIZE)?,
        "process 7 greys out Threshold and Size, not Texture and Clarity",
    )?;
    let buttons = widgets(client, BUTTON)?;
    check(
        buttons.len() == 1 && buttons[0]["label"] == "Update to Current Process",
        &format!("one Update button: {buttons:?}"),
    )?;
    client.check_labelled("Presence's Detail on process 7")?;
    let plain = export_once(client, &dir.join("before"), PREVIEW_EDGE)?;
    client.execute("develop.set", json!({ THRESHOLD: 100.0, SIZE: 90.0 }))?;
    let stored = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        stored["inspect"]["controls"][THRESHOLD].as_f64() == Some(100.0),
        "Threshold is stored under process 7",
    )?;
    let ignored = export_once(client, &dir.join("stored"), PREVIEW_EDGE)?;
    check(
        ignored == plain,
        "process 7 ignores a stored Threshold and Size: the export is byte-identical",
    )?;
    client.execute("edit.undo", json!({}))?;

    client.call("ui.click", json!({ "id": BUTTON }))?;
    let updated = client.screenshot("03-presence-process-updated")?;
    check(
        updated["inspect"]["process_version"] == latest
            && updated["inspect"]["controls"] == controls,
        &format!("Update moves it to process {latest}, keeping Texture and Clarity"),
    )?;
    check(
        enabled(client, THRESHOLD)? && enabled(client, SIZE)?,
        &format!("process {latest} enables Threshold and Size"),
    )?;
    let current = export_once(client, &dir.join("updated"), PREVIEW_EDGE)?;
    check(
        current != plain,
        &format!("process {latest}'s Texture and Clarity change the export"),
    )?;
    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undone["inspect"]["process_version"] == 7,
        "undo returns to process 7",
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "presence_detail", "expanded": false }),
    )?;
    eprintln!("presence on process 7: Threshold and Size disabled, ignored, then updated");
    Ok(())
}

/// Update to Current Process (#140): the photo edited under process 2 opens
/// with Sharpening greyed out and an Update button on its heading
/// (`03-process-old.png`); the button moves it to the latest process,
/// keeping the edits, as one undo step (`03-process-updated.png`). Undo
/// and redo move it back and forth.
fn update_process(client: &mut Client, photos: u64, name: &str) -> Result<(), Box<dyn Error>> {
    const AMOUNT: &str = "slider.detail.sharpen_amount";
    const BUTTON: &str = "develop.update_process";
    let latest = ProcessVersion::LATEST.number();
    to_grid(client)?;
    let mut found = false;
    for index in 0..photos {
        client.execute("library.select", json!({ "index": index }))?;
        let inspect = client.call("ui.inspect", json!({}))?;
        if inspect["process_version"] == 2 {
            found = true;
            break;
        }
    }
    check(found, "the Library reports the seeded photo's process 2")?;
    client.execute("library.open", json!({}))?;
    show_panel_row(client, AMOUNT)?;
    let old = client.screenshot("03-process-old")?;
    let inspect = &old["inspect"];
    check(
        inspect["file"]
            .as_str()
            .is_some_and(|file| file.ends_with(name)),
        &format!("{name} opens in Develop"),
    )?;
    check(
        inspect["process_version"] == 2 && inspect["latest_process"] == latest,
        &format!("Develop reports process 2 of {latest}"),
    )?;
    let widget = |client: &mut Client, id: &str| -> Result<Value, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id).cloned())
            .ok_or_else(|| format!("no `{id}` in ui.widgets").into())
    };
    check(
        widget(client, AMOUNT)?["enabled"] == false,
        "process 2 greys out Sharpening",
    )?;
    let button = widget(client, BUTTON)?;
    check(
        button["role"] == "button" && button["label"] == "Update to Current Process",
        &format!("the Sharpening heading has an Update button: {button}"),
    )?;
    client.check_labelled("Develop on process 2")?;
    let controls = inspect["controls"].clone();
    check(
        controls["light.exposure"].as_f64() == Some(0.5)
            && controls["light.contrast"].as_f64() == Some(30.0),
        "the seeded edit shows",
    )?;

    client.call("ui.click", json!({ "id": BUTTON }))?;
    let updated = client.screenshot("03-process-updated")?;
    let inspect = &updated["inspect"];
    eprintln!("update process: {}", inspect["history"]);
    check(
        inspect["process_version"] == latest,
        &format!("Update moves the photo to process {latest}"),
    )?;
    check(
        inspect["controls"] == controls,
        "Update keeps every adjustment",
    )?;
    check(
        inspect["history"]["undo"] == "Undo Update Process",
        "Update is one undo step",
    )?;
    check(
        widget(client, AMOUNT)?["enabled"] != false,
        &format!("process {latest} enables Sharpening"),
    )?;
    check(
        client.call("ui.widgets", json!({ "contains": BUTTON }))?["widgets"]
            .as_array()
            .is_some_and(|widgets| widgets.iter().all(|widget| widget["id"] != BUTTON)),
        "the Update button goes away",
    )?;
    check(
        inspect["render"]["status"] == "settled",
        "the updated photo renders",
    )?;

    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undone["inspect"]["process_version"] == 2 && undone["inspect"]["controls"] == controls,
        "undo restores process 2",
    )?;
    client.execute("edit.redo", json!({}))?;
    let redone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        redone["inspect"]["process_version"] == latest,
        &format!("redo moves it to process {latest} again"),
    )?;
    // The K10D's PEF has no lens profile (#92): process 7 changes nothing
    // in its framing, and the checkbox and its command are unavailable.
    let lens = &redone["inspect"]["lens"];
    eprintln!("lens: {name}: {lens}");
    if name.ends_with(".pef") {
        check(
            lens["has_profile"] == false
                && lens["applied"] == false
                && lens["available"] == false
                && redone["inspect"]["framing"]["lens_profile"] == false,
            &format!("process 7 corrects no lens profile on {name}: {lens}"),
        )?;
        check(
            client
                .execute("develop.lens.profile", json!({ "enabled": false }))
                .is_err(),
            "develop.lens.profile is unavailable without a profile",
        )?;
        let reason = lens["reason"].as_str().unwrap_or_default();
        // Lens starts collapsed (#204); the checkbox sits above Distortion.
        client.execute(
            "develop.section",
            json!({ "section": "lens", "expanded": true }),
        )?;
        show_panel_row(client, "slider.geometry.distortion")?;
        check(
            client.call("ui.widgets", json!({ "contains": "develop.lens.profile" }))?["widgets"]
                .as_array()
                .and_then(|widgets| {
                    widgets
                        .iter()
                        .find(|widget| widget["id"] == "develop.lens.profile")
                })
                .is_some_and(|widget| widget["enabled"] == false),
            &format!("the checkbox is disabled: {reason}"),
        )?;
        client.execute(
            "develop.section",
            json!({ "section": "lens", "expanded": false }),
        )?;
    }
    eprintln!("update process: {name} 2 -> {latest}, undone and redone");
    Ok(())
}

/// Whether every control reads its default: zero, or the neutral white
/// balance while As Shot shows the photo's own.
/// The controls whose default is not 0: process 6's sharpening (#127).
/// Shows the grid, from Develop or the Loupe; `--only process` starts
/// there already, where `view.grid` is disabled.
fn to_grid(client: &mut Client) -> Result<(), Box<dyn Error>> {
    if client.call("ui.inspect", json!({}))?["mode"] != "library" {
        client.execute("view.grid", json!({}))?;
    }
    Ok(())
}

fn nonzero_default(id: &str) -> Option<f64> {
    match id {
        "detail.sharpen_amount" => Some(40.0),
        "detail.sharpen_radius" => Some(1.0),
        "detail.sharpen_detail" | "effects.grain_size" => Some(25.0),
        "detail.texture_threshold" | "detail.clarity_size" | "effects.grain_roughness" => {
            Some(50.0)
        }
        "lut.strength" | "lens.vignetting_roundness" => Some(100.0),
        "lens.vignetting_midpoint"
        | "effects.vignette_midpoint"
        | "effects.vignette_feather"
        | "color_grading.blending" => Some(50.0),
        "lens.defringe_purple_hue_min" => Some(250.0),
        "lens.defringe_purple_hue_max" => Some(320.0),
        "lens.defringe_green_hue_min" => Some(90.0),
        "lens.defringe_green_hue_max" => Some(150.0),
        _ => None,
    }
}

pub(super) fn all_default(controls: &Value) -> bool {
    controls.as_object().is_some_and(|controls| {
        controls.iter().all(|(id, value)| {
            id.starts_with("white_balance.")
                || value.as_f64() == Some(nonzero_default(id).unwrap_or(0.0))
        })
    })
}
