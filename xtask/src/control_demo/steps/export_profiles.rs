use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    export_profiles(
        client,
        &demo.dir.join("export-profiles"),
        &demo.dir.join("presets"),
    )
}

/// The name template [`export_profiles`] saves: web exports by year and month.
const WEB_TEMPLATE: &str = "{YYYY}/{MM}/{date}-{original}";

/// Export profiles and path templates (#298): two photos, a "Web & sharing"
/// profile saved from the dialog with output sharpening for Screen at
/// Standard (#300; `04-export-profile.png`, then Custom's sliders in
/// `04-export-sharpening-custom.png`), then File ▸
/// Export with ▸ Web & sharing, which exports without the dialog into
/// `Web/YYYY/MM/YYYYMMDD-<original>.jpg` at a long edge of 2000; with the
/// folder gone, Export with opens the dialog with the profile chosen and a
/// note (`04-export-with-missing-folder.png`), and its Export creates it.
fn export_profiles(client: &mut Client, dir: &Path, presets: &Path) -> Result<(), Box<dyn Error>> {
    let web = dir.join("Web");
    fs::create_dir_all(&web)?;
    let web_path = web
        .to_str()
        .ok_or("the export path is not UTF-8")?
        .to_owned();
    // The steps after this one expect the photo and view it found.
    let before = client.call("ui.inspect", json!({}))?;
    let was_develop = before["mode"] == "develop";
    if before["mode"] != "library" {
        client.execute("view.grid", json!({}))?;
    }
    let inspect = client.call("ui.inspect", json!({}))?;
    let was_file = inspect["library"]["current"]["file"]
        .as_str()
        .map(str::to_owned);
    let photos = inspect["library"]["photos"].as_u64().unwrap_or(0);
    check(photos >= 2, "the grid has two photos to export")?;
    let mut stems = Vec::new();
    for index in 0..2 {
        client.execute("library.select", json!({ "index": index }))?;
        let file = client.call("ui.inspect", json!({}))?["library"]["current"]["file"]
            .as_str()
            .ok_or("the grid has no current photo")?
            .to_owned();
        let stem = Path::new(&file)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or("the photo has no name")?
            .to_owned();
        stems.push(stem);
    }
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.select", json!({ "index": 1, "extend": true }))?;

    // The dialog: a folder, the size and the template, saved as a profile.
    client.execute("export.open", json!({}))?;
    client.execute("export.choose_folder", json!({ "path": web_path }))?;
    client.execute(
        "export.profile.save",
        json!({
            "name": "Web & sharing",
            "size": "2000",
            "template": WEB_TEMPLATE,
            "sharpen": "screen",
            "sharpen_level": "standard",
        }),
    )?;
    let shot = client.screenshot("04-export-profile")?;
    let state = &shot["inspect"]["export"];
    check(
        state["sharpen"]
            == json!({
                "for": "screen", "level": "standard",
                "amount": 70.0, "radius": 0.7, "threshold": 2.0,
            })
            && state["profile_summary"] == "2000 px, JPEG 90, Sharpen for Screen (Standard)",
        &format!(
            "the profile sharpens for Screen at Standard ({}, {})",
            state["sharpen"], state["profile_summary"]
        ),
    )?;
    eprintln!(
        "export profiles: {} chosen, template {}, e.g. {}",
        state["profile"], state["template"], state["example"]
    );
    check(
        state["profiles"] == json!(["Web & sharing"])
            && state["profile"] == "Web & sharing"
            && state["profile_modified"] == false,
        &format!("the dialog saved and chose “Web & sharing” ({state})"),
    )?;
    check(
        state["template"] == WEB_TEMPLATE && state["problem"] == "",
        &format!("the template is accepted ({})", state["problem"]),
    )?;
    let example = state["example"].as_str().unwrap_or_default().to_owned();
    check(
        dated_path(&example, &stems[0]),
        &format!(
            "the example is YYYY/MM/YYYYMMDD-{}.jpg ({example})",
            stems[0]
        ),
    )?;
    client.check_labelled("the export dialog with a profile")?;
    let saved = fs::read_to_string(presets.join("Export Profiles.json"))?;
    check(
        saved.contains("\"Web & sharing\"") && saved.contains(WEB_TEMPLATE),
        "the profile is in Export Profiles.json in the presets folder",
    )?;
    let saved: Value = serde_json::from_str(&saved)?;
    check(
        saved["profiles"][0]["sharpen"] == json!({ "for": "screen", "level": "standard" }),
        &format!(
            "Export Profiles.json has the sharpening ({})",
            saved["profiles"][0]["sharpen"]
        ),
    )?;

    // Custom shows its sliders, starting from Standard's values; back to
    // Standard, the dialog matches the profile again.
    let level = |client: &mut Client, index: usize| -> Result<Value, Box<dyn Error>> {
        client.call("ui.click", json!({ "id": "export.sharpen_level" }))?;
        client.call(
            "ui.click",
            json!({ "id": format!("export.sharpen_level.{index}") }),
        )?;
        Ok(client.call("ui.inspect", json!({}))?["export"].clone())
    };
    let sliders = |client: &mut Client| -> Result<Vec<String>, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": "slider.export.sharpen" }))?;
        Ok(found["widgets"]
            .as_array()
            .ok_or("no widgets")?
            .iter()
            .filter_map(|widget| widget["id"].as_str().map(str::to_owned))
            .collect())
    };
    level(client, 3)?;
    let shot = client.screenshot("04-export-sharpening-custom")?;
    let state = &shot["inspect"]["export"];
    check(
        state["sharpen"]
            == json!({
                "for": "screen", "level": "custom",
                "amount": 70.0, "radius": 0.7, "threshold": 2.0,
            }),
        &format!("Custom starts from Standard ({})", state["sharpen"]),
    )?;
    let shown = sliders(client)?;
    for slider in [
        "slider.export.sharpen_amount",
        "slider.export.sharpen_radius",
        "slider.export.sharpen_threshold",
    ] {
        check(
            shown.iter().any(|id| id == slider),
            &format!("Custom shows {slider}"),
        )?;
    }
    client.check_labelled("the Custom sharpening sliders")?;
    let state = level(client, 1)?;
    check(
        state["sharpen"]["level"] == "standard" && state["profile_modified"] == false,
        &format!("back to Standard, as saved ({})", state["sharpen"]),
    )?;
    check(
        sliders(client)?.is_empty(),
        "the sliders show only for Custom",
    )?;
    client.call("ui.click", json!({ "id": "export.close" }))?;

    // File ▸ Export with ▸ Web & sharing: no dialog.
    let exported = |client: &mut Client, how: &str| -> Result<Vec<PathBuf>, Box<dyn Error>> {
        let deadline = Instant::now() + Duration::from_millis(SETTLE_TIMEOUT_MS);
        let export = loop {
            let inspect = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
            let export = inspect["inspect"]["export"].clone();
            if export["running"] == false && export["dialog_open"] == false {
                break export;
            }
            if Instant::now() > deadline {
                return Err(format!("{how} did not finish: {export}").into());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        eprintln!("export profiles: {how}: {}", export["status"]);
        check(
            export["status"]
                .as_str()
                .is_some_and(|status| status.contains("“Web & sharing”")),
            &format!("{how} reports the profile ({})", export["status"]),
        )?;
        let mut written = Vec::new();
        let mut folders = vec![web.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder)? {
                let path = entry?.path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    written.push(path.strip_prefix(&web)?.to_path_buf());
                }
            }
        }
        written.sort();
        Ok(written)
    };
    let check_written = |written: &[PathBuf], how: &str| -> Result<(), Box<dyn Error>> {
        check(
            written.len() == 2,
            &format!("{how} wrote two files ({written:?})"),
        )?;
        for stem in &stems {
            let file = written
                .iter()
                .find(|path| {
                    path.to_str()
                        .is_some_and(|path| dated_path(&path.replace('\\', "/"), stem))
                })
                .ok_or(format!(
                    "{how} wrote no YYYY/MM/YYYYMMDD-{stem}.jpg ({written:?})"
                ))?;
            let path = web.join(file);
            check_jpeg(&path)?;
            let (width, height) = image::image_dimensions(&path)?;
            check(
                width.max(height) == 2000,
                &format!(
                    "{} has a long edge of 2000 ({width}x{height})",
                    file.display()
                ),
            )?;
        }
        Ok(())
    };
    let commands = client.call("commands.list", json!({}))?;
    let with = commands
        .as_array()
        .and_then(|list| {
            list.iter()
                .find(|command| command["id"] == "export.with_profile")
        })
        .cloned()
        .unwrap_or(Value::Null);
    check(
        with["menu"] == "File > Export with" && with["enabled"] == true,
        &format!("File ▸ Export with is enabled ({with})"),
    )?;
    let started = Instant::now();
    client.execute("export.with_profile", json!({ "name": "Web & sharing" }))?;
    let written = exported(client, "Export with")?;
    eprintln!(
        "export profiles: Export with wrote {written:?} in {:.0} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    check_written(&written, "Export with")?;
    check(
        written.iter().any(|path| Path::new(&example) == path),
        &format!("the example names the first photo's file ({example})"),
    )?;

    // The folder gone: Export with opens the dialog instead.
    fs::remove_dir_all(&web)?;
    client.execute("export.with_profile", json!({ "index": 0 }))?;
    let shot = client.screenshot("04-export-with-missing-folder")?;
    let state = &shot["inspect"]["export"];
    eprintln!("export profiles: missing folder: {}", state["folder_note"]);
    check(
        state["dialog_open"] == true
            && state["profile"] == "Web & sharing"
            && state["problem"] == ""
            && state["folder_note"]
                .as_str()
                .is_some_and(|note| note.contains("missing")),
        &format!("Export with opens the dialog with a note for the missing folder ({state})"),
    )?;
    client.execute("export.start", json!({}))?;
    let written = exported(client, "the dialog's Export")?;
    check_written(&written, "the dialog's Export")?;

    // The dialog now remembers "Web & sharing", its template and its
    // sharpening (#300); the later steps' exports name their own
    // (`export_with`).

    if let Some(file) = was_file {
        for index in 0..photos {
            client.execute("library.select", json!({ "index": index }))?;
            if client.call("ui.inspect", json!({}))?["library"]["current"]["file"] == file.as_str()
            {
                break;
            }
        }
    }
    if was_develop {
        client.execute("library.open", json!({}))?;
    }
    Ok(())
}

/// `path` is `YYYY/MM/YYYYMMDD-<stem>.jpg`, [`WEB_TEMPLATE`]'s name for
/// `stem`, with a date that agrees with its folders.
fn dated_path(path: &str, stem: &str) -> bool {
    let digits = |text: &str, count: usize| {
        text.len() == count && text.bytes().all(|byte| byte.is_ascii_digit())
    };
    let parts: Vec<&str> = path.split('/').collect();
    let [year, month, name] = parts.as_slice() else {
        return false;
    };
    let Some(date) = name.strip_suffix(&format!("-{stem}.jpg")) else {
        return false;
    };
    digits(year, 4)
        && digits(month, 2)
        && digits(date, 8)
        && date.starts_with(&format!("{year}{month}"))
}
