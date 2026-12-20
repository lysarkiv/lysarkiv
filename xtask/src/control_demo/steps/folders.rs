use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    folders(client, demo.photos, demo.folder, demo.dir)
}

/// FOLDERS (#227 step 2): the opened folder under its volume; Add Folder
/// to Catalog… catalogues a folder with a subfolder in the background
/// without changing the source; its counts include the subfolder's;
/// Include Subfolders, a background check, the volume as a source and the
/// header's label finding the row. The demo's own copies, never the
/// fixtures, are added.
fn folders(
    client: &mut Client,
    photos: u64,
    folder: &Path,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    let inspect = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["library"].clone())
    };
    let catalogued = |library: &Value, name: &str| -> Option<Value> {
        library["folders"]["volumes"]
            .as_array()?
            .iter()
            .flat_map(|volume| volume["folders"].as_array().cloned().unwrap_or_default())
            .find(|folder| folder["name"] == name)
    };
    let row = |library: &Value, kind: &str, name: &str| -> Option<Value> {
        library["sidebar"]["rows"]
            .as_array()?
            .iter()
            .find(|row| row["kind"] == kind && row["name"] == name)
            .cloned()
    };
    let wait = |client: &mut Client,
                what: &str,
                done: &dyn Fn(&Value) -> bool|
     -> Result<(Value, u128), Box<dyn Error>> {
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            if done(&library) {
                return Ok((library, started.elapsed().as_millis()));
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!("timed out waiting for {what}: {}", library["folders"]).into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let idle = |library: &Value| library["scans"].as_array().is_some_and(Vec::is_empty);

    let library = inspect(client)?;
    let name = folder
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the folder has no name")?;
    let opened = row(&library, "folder", name);
    eprintln!(
        "FOLDERS: {} volume(s), tree read in {:.2} ms; {name}: {}",
        library["folders"]["volumes"].as_array().map_or(0, Vec::len),
        number(&library["folders"]["tree_ms"]).unwrap_or(f64::NAN),
        opened
            .as_ref()
            .map_or(Value::Null, |row| row["count"].clone()),
    );
    check(
        library["sidebar"]["sections"]["folders"] == true
            && opened.as_ref().is_some_and(|row| {
                row["current"] == true && row["count"].as_str() == Some(photos.to_string().as_str())
            }),
        "FOLDERS lists the opened folder with its photos, under its volume",
    )?;
    check(
        library["sidebar"]["rows"]
            .as_array()
            .is_some_and(|rows| rows.iter().all(|row| row["key"] != "folder")),
        "CATALOG no longer lists the folder opened last",
    )?;

    // A trip with a day in a subfolder: the demo's own links to the
    // fixtures.
    let mut originals: Vec<PathBuf> = fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| raw_loader::formats::is_raw_path(path))
        .collect();
    originals.sort();
    let trip = dir.join("folders").join("Trip");
    let day = trip.join("Day 2");
    fs::create_dir_all(&day)?;
    for (original, into) in originals.iter().zip([&trip, &day]) {
        let to = into.join(original.file_name().ok_or("no file name")?);
        if fs::hard_link(original, &to).is_err() {
            fs::copy(original, &to)?;
        }
    }
    let expected = originals.len().min(2) as u64;
    let trip_path = trip.canonicalize()?;
    let trip_text = trip_path.to_str().ok_or("the trip is not UTF-8")?;
    client.execute("library.folder.add", json!({ "path": trip_text }))?;
    let (library, took) = wait(client, "Trip in FOLDERS", &|library| {
        catalogued(library, "Trip").is_some_and(|trip| trip["photos"] == expected) && idle(library)
    })?;
    eprintln!("Add Folder to Catalog…: Trip's {expected} photos catalogued in {took} ms");
    check(
        library["source"]["kind"] == "folder" && library["photos"] == photos,
        "Add Folder to Catalog… leaves the source",
    )?;

    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": trip_text }),
    )?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let library = &shown["inspect"]["library"];
    check(
        library["source"]["kind"] == "folder"
            && library["source"]["subfolders"] == true
            && library["photos"] == expected,
        &format!("Trip shows Day 2's photo too ({})", library["source"]),
    )?;
    if expected == 2 {
        let day_row = row(library, "folder", "Day 2");
        check(
            day_row.is_some_and(|row| row["count"] == "1"),
            "Day 2 is listed inside Trip with its photo",
        )?;
        client.execute("library.source", json!({ "subfolders": false }))?;
        let own = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        check(
            own["inspect"]["library"]["photos"] == 1
                && own["inspect"]["library"]["source"]["subfolders"] == false,
            "without Include Subfolders, Trip shows its own photo",
        )?;
        client.execute("library.source", json!({ "subfolders": true }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    }
    client.execute("library.sidebar", json!({ "reveal": true }))?;
    let shot = client.screenshot("02-folders-sidebar")?;
    client.check_labelled("FOLDERS")?;
    check(
        row(&shot["inspect"]["library"], "folder", "Trip")
            .is_some_and(|row| row["current"] == true),
        "the header's label finds Trip's row",
    )?;

    // A check walks Trip again in the background, adding nothing (#399).
    client.execute("library.folder.sync", json!({ "check": true }))?;
    let (_, took) = wait(client, "the check", &|library| idle(library))?;
    eprintln!("Check: Trip walked in {took} ms");

    // The volume shows every photo on it, from the catalog.
    let volume = shot["inspect"]["library"]["folders"]["volumes"]
        .as_array()
        .and_then(|volumes| {
            volumes.iter().find(|volume| {
                volume["folders"]
                    .as_array()
                    .is_some_and(|folders| folders.iter().any(|folder| folder["name"] == "Trip"))
            })
        })
        .map(|volume| volume["id"].clone())
        .ok_or("Trip's volume is not listed")?;
    client.execute("library.source", json!({ "kind": "volume", "id": volume }))?;
    let on_volume = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        on_volume["inspect"]["library"]["source"]["kind"] == "volume"
            && on_volume["inspect"]["library"]["photos"].as_u64() >= Some(photos + expected),
        "the volume shows the photos of its catalogued folders",
    )?;

    // Back to the folder for the steps that follow.
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": folder.to_str().ok_or("the folder is not UTF-8")? }),
    )?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        back["inspect"]["library"]["source"]["kind"] == "folder"
            && back["inspect"]["library"]["photos"] == photos,
        "the folder is the source again",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    Ok(())
}
