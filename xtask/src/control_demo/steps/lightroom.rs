use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    lightroom(client, &demo.dir.join("lightroom"))
}

/// `01-info.png` (#191): the grid's Info panel, shown and hidden again.
/// File ▸ Import Lightroom Catalog… (#185) on a synthetic catalog: the
/// dry run, a moved root, and Cancel, which writes nothing.
fn lightroom(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    let fixture = lightroom_import::synthetic::create(dir)?;
    let catalog = fs::read(&fixture.catalog)?;
    let before = client.call("ui.inspect", json!({}))?;
    let photos = before["library"]["photos"].clone();
    let path = |path: &Path| -> Result<String, Box<dyn Error>> {
        Ok(path
            .to_str()
            .ok_or("the fixture path is not UTF-8")?
            .to_owned())
    };
    let large = lightroom_import::synthetic::create_large(&dir.join("progress"), 142_416)?;
    let large_before = fs::read(&large.catalog)?;
    client.execute("lightroom.open", json!({ "path": path(&large.catalog)? }))?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let progress = client.call("ui.inspect", json!({}))?;
        let progress = &progress["lightroom"]["progress"];
        if progress["step"] == "Matching photos to files on disk"
            && progress["done"].as_f64().is_some_and(|done| done > 0.0)
        {
            break;
        }
        check(
            Instant::now() < deadline,
            "the reader reports matching progress",
        )?;
        std::thread::sleep(Duration::from_millis(10));
    }
    let progress = client.call(
        "ui.screenshot",
        json!({
            "name": "01-lightroom-progress.png",
            "settle": false,
        }),
    )?;
    check(
        progress["inspect"]["lightroom"]["busy"] == true
            && progress["inspect"]["lightroom"]["progress"]["cancellable"] == true,
        "the progress screenshot shows a running, cancellable read",
    )?;
    client.execute("lightroom.cancel", json!({}))?;
    let cancelled = client.call("ui.inspect", json!({}))?;
    check(
        cancelled["lightroom"]["dialog_open"] == false
            && cancelled["library"]["photos"] == photos
            && fs::read(&large.catalog)? == large_before,
        "cancelling the read closes it without changing the Lightroom catalog or the archive",
    )?;
    let importing =
        lightroom_import::synthetic::create_import_progress(&dir.join("import-progress"), 20_000)?;
    client.execute(
        "lightroom.open",
        json!({ "path": path(&importing.catalog)? }),
    )?;
    wait_import_idle(client)?;
    client.execute("lightroom.develop", json!({ "import": true }))?;
    wait_import_idle(client)?;
    for (step, name) in [
        (
            "Reading orientation and develop settings",
            "01-lightroom-import-orientation.png",
        ),
        (
            "Writing photos to the Library",
            "01-lightroom-import-writing.png",
        ),
    ] {
        client.execute("lightroom.import", json!({}))?;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let state = client.call("ui.inspect", json!({}))?;
            let state = &state["lightroom"];
            let progress = &state["progress"];
            if progress["step"] == step && progress["done"].as_f64().is_some_and(|done| done > 0.0)
            {
                break;
            }
            check(
                state["busy"] == true && Instant::now() < deadline,
                &format!("the import reports {step}"),
            )?;
            std::thread::sleep(Duration::from_millis(10));
        }
        let shot = client.call("ui.screenshot", json!({ "name": name, "settle": false }))?;
        check(
            shot["inspect"]["lightroom"]["progress"]["cancellable"] == true,
            "Import progress is visible and cancellable",
        )?;
        client.execute("lightroom.stop", json!({}))?;
        wait_import_idle(client)?;
        let cancelled = client.call("ui.inspect", json!({}))?;
        check(
            cancelled["lightroom"]["problem"] == "Import cancelled; nothing was changed."
                && cancelled["library"]["photos"] == photos,
            "Cancel rolls back the import",
        )?;
        // Clear the cancellation message by restoring the chosen policy.
        client.execute("lightroom.policy", json!({ "policy": "fill-empty" }))?;
    }
    background(client, dir, &photos)?;
    client.execute("lightroom.open", json!({ "path": path(&fixture.catalog)? }))?;
    let shot = client.screenshot("01-lightroom")?;
    let state = &shot["inspect"]["lightroom"];
    let count = |state: &Value, label: &str| {
        state["counts"][label]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    eprintln!(
        "lightroom: {} in the catalog, {} found, {} missing, {} virtual copies",
        count(state, "In the catalog"),
        count(state, "Found on disk"),
        count(state, "Missing"),
        count(state, "Virtual copies"),
    );
    check(
        state["dialog_open"] == true && state["has_report"] == true && state["busy"] == false,
        "the Lightroom dialog shows its dry-run report",
    )?;
    check(
        count(state, "Found on disk") == "3" && count(state, "Missing") == "2",
        "the dry run finds 3 photos by path and misses 2",
    )?;
    check(
        count(state, "Virtual copies") == "1" && count(state, "Other formats") == "1",
        "the dry run reports the virtual copy and the JPEG",
    )?;
    check(
        state["fields"]["Keywords"]["changes"] == "2",
        "the dry run counts the keywords it would import",
    )?;
    check(
        state["import_label"] == "Import 3 Photos",
        "the import button counts the photos",
    )?;
    client.check_labelled("the Lightroom import dialog")?;
    let inside = client.call("ui.widgets", json!({ "contains": "lightroom" }))?;
    let window = &shot["inspect"]["window"];
    let scale = number(&window["scale_factor"]).unwrap_or(1.0);
    let (width, height) = (
        number(&window["width"]).unwrap_or(0.0) / scale,
        number(&window["height"]).unwrap_or(0.0) / scale,
    );
    for widget in inside["widgets"].as_array().into_iter().flatten() {
        let rect = &widget["rect"];
        let (x, y) = (
            number(&rect["x"]).unwrap_or(-1.0),
            number(&rect["y"]).unwrap_or(-1.0),
        );
        let right = x + number(&rect["width"]).unwrap_or(0.0);
        let bottom = y + number(&rect["height"]).unwrap_or(0.0);
        check(
            x >= 0.0 && y >= 0.0 && right <= width + 0.5 && bottom <= height + 0.5,
            &format!("{} fits the {width:.0}x{height:.0} window", widget["id"]),
        )?;
    }
    client.click_button("Show Copy Differences")?;
    let copies = client.screenshot("01-lightroom-copies")?;
    let details = &copies["inspect"]["lightroom"]["copy_details"];
    check(
        details[0].as_str().is_some_and(|line| {
            line.contains("harbour.raf - Copy 1")
                && line.contains("Rating: 4\u{2605}; master: 3\u{2605}")
                && line.contains("Mouritz/H\u{00f8}rslev")
        }),
        "the report shows the copy's rating and keyword differences",
    )?;
    client.click_button("Hide Copy Differences")?;

    let moved = state["roots"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|root| root["recorded"] == fixture.moved_root.as_str())
        .and_then(|root| root["index"].as_i64())
        .ok_or("the dry run lists the moved root")?;
    client.execute(
        "lightroom.remap",
        json!({ "index": moved, "path": path(&fixture.moved)? }),
    )?;
    let shot = client.screenshot("01-lightroom-remapped")?;
    let state = &shot["inspect"]["lightroom"];
    check(
        count(state, "Found on disk") == "4" && state["import_label"] == "Import 4 Photos",
        "choosing the moved root's folder matches one more photo",
    )?;
    let tree =
        |state: &Value, label: &str| state["tree"][label].as_str().unwrap_or_default().to_owned();
    eprintln!(
        "lightroom: {} keywords ({} unused), {} collections, {} smart",
        tree(state, "Keywords"),
        tree(state, "Unused keywords"),
        tree(state, "Collections"),
        tree(state, "Smart collections"),
    );
    check(
        tree(state, "Keywords") == "6"
            && tree(state, "Collections") == "4"
            && tree(state, "Smart collections") == "2",
        "the dry run counts Lightroom's keyword tree and collections",
    )?;
    client.execute("lightroom.unused", json!({ "include": true }))?;
    let with_unused = client.call("ui.inspect", json!({}))?;
    check(
        tree(&with_unused["lightroom"], "Keywords") == "8"
            && with_unused["lightroom"]["include_unused"] == true,
        "\"Also import unused keywords\" adds the 2 unused keywords",
    )?;
    client.execute("lightroom.unused", json!({ "include": false }))?;

    client.execute("lightroom.cancel", json!({}))?;
    let after = client.call("ui.inspect", json!({}))?;
    check(
        after["lightroom"]["dialog_open"] == false,
        "Cancel closes the dialog",
    )?;
    check(
        after["library"]["photos"] == photos,
        "Cancel adds no photos",
    )?;
    check(
        fs::read(&fixture.catalog)? == catalog,
        "the Lightroom catalog is unchanged",
    )?;

    // The backfill: no earlier import here, so nothing to apply.
    client.execute("lightroom.backfill", json!({}))?;
    let mut backfill = client.call("ui.inspect", json!({}))?;
    for _ in 0..100 {
        if backfill["lightroom"]["busy"] == false {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        backfill = client.call("ui.inspect", json!({}))?;
    }
    check(
        backfill["lightroom"]["backfill"] == true
            && backfill["lightroom"]["problem"]
                .as_str()
                .is_some_and(|problem| problem.starts_with("Nothing to apply")),
        "Apply Lightroom Collections and Keywords finds nothing to apply",
    )?;
    client.execute("lightroom.cancel", json!({}))?;
    Ok(())
}

/// #364: Continue in background leaves the import running, with progress and Cancel
/// Import in the Library's status bar; quitting asks Cancel import? first.
/// Large enough that the import is still running for the screenshots.
fn background(client: &mut Client, dir: &Path, photos: &Value) -> Result<(), Box<dyn Error>> {
    client.execute("lightroom.cancel", json!({}))?;
    let large =
        lightroom_import::synthetic::create_import_progress(&dir.join("background"), 100_000)?;
    let catalog = large
        .catalog
        .to_str()
        .ok_or("the fixture path is not UTF-8")?;
    client.execute("lightroom.open", json!({ "path": catalog }))?;
    wait_import_idle(client)?;
    client.execute("lightroom.import", json!({}))?;
    client.execute("lightroom.cancel", json!({}))?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let state = client.call("ui.inspect", json!({}))?;
        let state = &state["lightroom"];
        if state["progress"]["edits_paused"] == true
            && state["progress"]["done"]
                .as_f64()
                .is_some_and(|done| done > 0.0)
        {
            break;
        }
        check(
            state["background"]["running"] == true && Instant::now() < deadline,
            "the import runs in the background",
        )?;
        std::thread::sleep(Duration::from_millis(10));
    }
    let shot = client.call(
        "ui.screenshot",
        json!({ "name": "01-lightroom-import-background.png", "settle": false }),
    )?;
    let state = &shot["inspect"]["lightroom"];
    check(
        state["dialog_open"] == false
            && state["background"]["status_visible"] == true
            && state["background"]["status"]
                .as_str()
                .is_some_and(|status| status.starts_with("Saving edits is paused"))
            && state["progress"]["cancellable"] == true,
        "the status bar shows the import's progress and Cancel Import",
    )?;
    client.execute("lightroom.show", json!({}))?;
    let reopened = client.call(
        "ui.screenshot",
        json!({ "name": "01-lightroom-import-reopened.png", "settle": false }),
    )?;
    check(
        reopened["inspect"]["lightroom"]["dialog_open"] == true
            && reopened["inspect"]["lightroom"]["progress"]["edits_paused"] == true,
        "Show progress reopens the same import and explains the saving pause",
    )?;
    client.execute("lightroom.cancel", json!({}))?;
    // Asks first, and Keep Importing leaves it running. The import is still
    // running here, so app.quit cannot quit the demo.
    client.execute("app.quit", json!({}))?;
    let shot = client.call(
        "ui.screenshot",
        json!({ "name": "01-lightroom-import-confirm.png", "settle": false }),
    )?;
    check(
        shot["inspect"]["lightroom"]["background"]["confirm"] == "quit",
        "quitting during an import asks Cancel import?",
    )?;
    client.execute("lightroom.confirm", json!({ "answer": "keep" }))?;
    client.execute("lightroom.stop", json!({}))?;
    wait_import_idle(client)?;
    let cancelled = client.call("ui.inspect", json!({}))?;
    check(
        cancelled["lightroom"]["background"]["problem"] == "Import cancelled; nothing was changed."
            && cancelled["lightroom"]["background"]["quit_requested"] == false
            && cancelled["library"]["photos"] == *photos,
        "Cancel Import in the status bar rolls back",
    )?;
    client.execute("lightroom.dismiss", json!({}))?;
    Ok(())
}

fn wait_import_idle(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let state = client.call("ui.inspect", json!({}))?;
        if state["lightroom"]["busy"] == false {
            return Ok(());
        }
        check(Instant::now() < deadline, "Lightroom work finishes")?;
        std::thread::sleep(Duration::from_millis(10));
    }
}
