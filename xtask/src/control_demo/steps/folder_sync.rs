use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    if demo.only {
        client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    }
    folder_sync(client, demo.photos, demo.folder, demo.dir)
}

/// Clicking a folder adds nothing (#399): with only Pictures/2026 added,
/// Pictures shows 2026's photo and leaves its own loose one out; a photo
/// copied into 2026 is counted when 2026 opens, and comes in only through
/// Sync Folder…'s review; with Settings ▸ Folders on, opening 2026 adds
/// the next one. The demo's own links to the folder's photos, removed from
/// the catalog again at the end.
fn folder_sync(
    client: &mut Client,
    photos: u64,
    folder: &Path,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    let wait = |client: &mut Client,
                what: &str,
                done: &dyn Fn(&Value) -> bool|
     -> Result<Value, Box<dyn Error>> {
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            if done(&library) {
                return Ok(library);
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!(
                    "timed out waiting for {what}: {} {:#}",
                    library["opened"], library["import"]["sheet"]
                )
                .into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let text = |path: &Path| -> Result<String, Box<dyn Error>> {
        Ok(path.to_str().ok_or("not UTF-8")?.to_owned())
    };
    let all = |library: &Value| -> Option<u64> {
        library["sidebar"]["rows"]
            .as_array()?
            .iter()
            .find(|row| row["key"] == "all")?["count"]
            .as_str()?
            .replace(',', "")
            .parse()
            .ok()
    };
    let idle = |library: &Value| library["scans"].as_array().is_some_and(Vec::is_empty);
    let show = |client: &mut Client, path: &Path| -> Result<(), Box<dyn Error>> {
        client.execute(
            "library.source",
            json!({ "kind": "folder", "path": text(path)? }),
        )?;
        Ok(())
    };

    let original = fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| raw_loader::formats::is_raw_path(path))
        .min()
        .ok_or("the folder has no RAW photo")?;
    let extension = original
        .extension()
        .and_then(|extension| extension.to_str())
        .ok_or("no extension")?
        .to_owned();
    let place = |into: &Path, name: &str| -> Result<(), Box<dyn Error>> {
        let to = into.join(format!("{name}.{extension}"));
        if fs::hard_link(&original, &to).is_err() {
            fs::copy(&original, &to)?;
        }
        Ok(())
    };
    let root = dir.join("folder-sync").join("Pictures");
    fs::create_dir_all(root.join("2026"))?;
    let pictures = root.canonicalize()?;
    let year = pictures.join("2026");
    place(&year, "first")?;
    place(&pictures, "loose")?;

    // Only 2026 is added.
    let before = all(&client.call("ui.inspect", json!({}))?["library"]).ok_or("All Photos")?;
    client.execute("library.folder.add", json!({ "path": text(&year)? }))?;
    wait(client, "2026 catalogued", &|library| {
        all(library) == Some(before + 1) && idle(library)
    })?;

    // Pictures shows what the catalog has below it and adds nothing.
    show(client, &pictures)?;
    let shot = client.screenshot("folder-sync-1-parent")?;
    let library = &shot["inspect"]["library"];
    check(
        library["opened"] == "catalog"
            && library["photos"] == 1
            && all(library) == Some(before + 1),
        &format!(
            "Pictures shows 2026's photo and adds nothing ({}, {} photos)",
            library["opened"], library["photos"]
        ),
    )?;

    // A photo copied into 2026 is counted when 2026 opens, not added.
    place(&year, "second")?;
    show(client, &year)?;
    wait(client, "2026 checked", &|library| {
        library["opened"] == "check" && library["uncatalogued"] == 1 && idle(library)
    })?;
    let shot = client.screenshot("folder-sync-2-check")?;
    let library = &shot["inspect"]["library"];
    check(
        library["photos"] == 1 && all(library) == Some(before + 1),
        "opening 2026 adds nothing and counts the new photo",
    )?;

    // Sync Folder… offers it in the import review; Import adds it.
    client.execute("library.folder.sync", json!({}))?;
    let library = wait(client, "the review", &|library| {
        library["import"]["sheet"]["listing"] == false
            && library["import"]["sheet"]["read"] == 2
    })?;
    let sheet = &library["import"]["sheet"];
    check(
        sheet["mode"] == "add"
            && sheet["catalogued"] == 1
            && sheet["checked"] == 1
            && all(&library) == Some(before + 1),
        "Sync Folder… offers the new photo and adds nothing yet",
    )?;
    client.screenshot("folder-sync-3-review")?;
    client.execute("library.import.start", json!({}))?;
    wait(client, "the import", &|library| {
        library["import"]["running"].is_null() && all(library) == Some(before + 2)
    })?;
    client.execute("library.import.dismiss", json!({}))?;

    // With Settings ▸ Folders on, opening 2026 adds the next one; Pictures
    // still adds nothing.
    client.execute("library.folder.auto_add", json!({ "enabled": true }))?;
    place(&year, "third")?;
    show(client, &year)?;
    wait(client, "the third photo", &|library| {
        library["opened"] == "add" && all(library) == Some(before + 3) && idle(library)
    })?;
    show(client, &pictures)?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        shown["inspect"]["library"]["opened"] == "catalog"
            && all(&shown["inspect"]["library"]) == Some(before + 3),
        "with the setting on, Pictures still adds nothing",
    )?;
    client.execute("app.settings", json!({}))?;
    // Folders is the last section: scroll down to it.
    client.call(
        "ui.scroll",
        json!({ "id": "settings.sidecars.auto", "window": "settings", "dx": 0, "dy": -600 }),
    )?;
    let shot = client.call(
        "ui.screenshot",
        json!({ "name": "folder-sync-4-settings", "window": "settings" }),
    )?;
    check(
        shot["inspect"]["settings"]["auto_add_folders"] == true,
        "Settings shows the folder setting on",
    )?;
    client.call(
        "ui.click",
        json!({ "id": "settings.folders.auto-add", "window": "settings" }),
    )?;
    let clicked = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        clicked["inspect"]["settings"]["auto_add_folders"] == false,
        "clicking the setting turns it off",
    )?;
    // Back to the top, so later steps find Settings as it opens.
    client.call(
        "ui.scroll",
        json!({ "id": "settings.folders.auto-add", "window": "settings", "dx": 0, "dy": 600 }),
    )?;
    client.execute("app.settings", json!({ "shown": false }))?;

    // Remove from Catalog…, so the later steps see the catalog as it was.
    client.execute(
        "library.folder.remove",
        json!({ "folder": text(&year)?, "confirm": true }),
    )?;
    show(client, folder)?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        back["inspect"]["library"]["source"]["kind"] == "folder"
            && back["inspect"]["library"]["photos"] == photos
            && all(&back["inspect"]["library"]) == Some(before),
        "the folder is the source again, and the catalog as it was",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    Ok(())
}
