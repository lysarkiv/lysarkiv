use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    keywords(client, demo.photos, demo.folder, demo.dir)
}

/// The keyword tree (#228 step 2), in the grid: Add Keywords… (Cmd-K)
/// opens and cancels; a typed `>` path and a pasted `|` path build
/// Places › Denmark › Copenhagen (and Aarhus) in the sidebar's KEYWORDS,
/// whose counts include the levels below and whose checkboxes show the
/// selection's; Denmark as the source shows the photos of both; a rename
/// is one undo step; the photo exports with each Keywords choice (step 3)
/// into this step's own folders under `dir`; then every step is undone,
/// leaving step 1's keywords. `02-keywords-add.png`,
/// `02-keywords-denmark.png`.
fn keywords(
    client: &mut Client,
    photos: u64,
    folder: &Path,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    let inspect = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["library"].clone())
    };
    fn find(level: &Value, name: &str) -> Option<Value> {
        level.as_array()?.iter().find_map(|keyword| {
            (keyword["name"] == name)
                .then(|| keyword.clone())
                .or_else(|| find(&keyword["children"], name))
        })
    }
    let keyword = |client: &mut Client, name: &str| -> Result<Value, Box<dyn Error>> {
        let library = inspect(client)?;
        find(&library["keywords"]["tree"], name).ok_or_else(|| format!("no keyword {name}").into())
    };
    let library = inspect(client)?;
    check(
        library["sidebar"]["sections"]["keywords"] == true,
        "the Library sidebar shows KEYWORDS",
    )?;
    let before = library["keywords"]["count"].as_u64().unwrap_or(0);

    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.keyword.assign", json!({}))?;
    let shot = client.screenshot("02-keywords-add")?;
    check(
        shot["inspect"]["library"]["keywords"]["dialog"]["kind"] == "add",
        "Cmd-K opens Add Keywords…",
    )?;
    client.check_labelled("Add Keywords…")?;
    client.call("ui.click", json!({ "id": "keyword.dialog.cancel" }))?;
    check(
        inspect(client)?["keywords"]["dialog"].is_null(),
        "Cancel closes it",
    )?;

    let mut steps = 0;
    client.execute(
        "library.keyword.assign",
        json!({ "keywords": "Places > Denmark > Copenhagen" }),
    )?;
    steps += 1;
    let with_two = photos >= 2;
    if with_two {
        client.execute("library.select", json!({ "index": 1 }))?;
        client.execute(
            "library.keyword.assign",
            json!({ "keywords": "Places|Denmark|Aarhus" }),
        )?;
        steps += 1;
        client.execute("library.select", json!({ "index": 0 }))?;
    }
    let tagged = photos.min(2);
    let places = keyword(client, "Places")?;
    let denmark = keyword(client, "Denmark")?;
    let copenhagen = keyword(client, "Copenhagen")?;
    eprintln!("keywords: {places}");
    check(
        copenhagen["path"] == "Places › Denmark › Copenhagen",
        "a typed `>` path makes every level",
    )?;
    check(
        places["photos"] == tagged && denmark["photos"] == tagged && copenhagen["photos"] == 1,
        "counts include the levels below, each photo once",
    )?;
    check(
        copenhagen["selected"] == 1 && denmark["selected"] == 1,
        "the checkboxes show the selected photo's keywords",
    )?;
    if with_two {
        check(
            keyword(client, "Aarhus")?["path"] == "Places › Denmark › Aarhus",
            "a pasted `|` path is a path too",
        )?;
    }
    let rows = inspect(client)?["sidebar"]["rows"].clone();
    check(
        rows.as_array()
            .into_iter()
            .flatten()
            .any(|row| row["kind"] == "keyword" && row["name"] == "Copenhagen"),
        "the new levels open, so Copenhagen shows in the sidebar",
    )?;

    client.execute(
        "library.source",
        json!({ "kind": "keyword", "id": denmark["id"] }),
    )?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let library = &shown["inspect"]["library"];
    check(
        library["source"]["kind"] == "keyword"
            && library["source"]["name"] == "Denmark"
            && library["photos"] == tagged,
        &format!(
            "Denmark shows the photos of the keywords below it ({})",
            library["source"]
        ),
    )?;
    client.screenshot("02-keywords-denmark")?;
    client.check_labelled("the KEYWORDS section")?;

    client.execute(
        "library.keyword.edit",
        json!({ "keyword": copenhagen["id"], "name": "København" }),
    )?;
    check(
        keyword(client, "København")?["path"] == "Places › Denmark › København",
        "Rename renames it",
    )?;
    client.execute("library.undo", json!({}))?;
    check(
        keyword(client, "Copenhagen").is_ok(),
        "one undo step renames it back",
    )?;
    steps += keyword_export(client, &denmark, &copenhagen, dir)?;

    for _ in 0..steps {
        client.execute("library.undo", json!({}))?;
    }
    let library = inspect(client)?;
    check(
        library["keywords"]["count"].as_u64().unwrap_or(0) == before,
        "undone, the tree is as it was",
    )?;
    check(
        library["source"]["kind"] == "all",
        "with Denmark gone, All Photos shows",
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

/// Export with the keyword hierarchy (#228 step 3): Denmark left out of
/// exports and København a synonym of Copenhagen, the selected photo is
/// exported with leaves only and then with hierarchy (the default, so the
/// remembered choice is as before), each into a fresh folder of this
/// step's under `dir`, and read back. Other steps' keywords on the photo
/// may be there too, so only these keywords are checked. Returns the
/// undo steps it added.
fn keyword_export(
    client: &mut Client,
    denmark: &Value,
    copenhagen: &Value,
    dir: &Path,
) -> Result<usize, Box<dyn Error>> {
    // Copenhagen's photo alone, whatever else Denmark holds.
    client.execute(
        "library.source",
        json!({ "kind": "keyword", "id": copenhagen["id"] }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute(
        "library.keyword.edit",
        json!({ "keyword": denmark["id"], "export": false }),
    )?;
    client.execute(
        "library.keyword.edit",
        json!({ "keyword": copenhagen["id"], "synonyms": "København" }),
    )?;
    // The flat keywords and the paths of the exported JPEG.
    type Written = (Vec<String>, Vec<String>);
    let mut exported = |choice: &str| -> Result<Written, Box<dyn Error>> {
        let folder = dir.join(format!("keywords-export-{choice}"));
        let _ = fs::remove_dir_all(&folder);
        let bytes = export_with(
            client,
            &folder,
            json!({ "size": "256", "metadata": true, "keywords": choice }),
        )?;
        let inspect = client.call("ui.inspect", json!({}))?;
        check(
            inspect["export"]["keywords"] == choice,
            &format!("the dialog keeps the {choice} choice"),
        )?;
        let embedded = raw_loader::read_jpeg_metadata(&bytes).embedded;
        Ok((embedded.keywords, embedded.hierarchical_keywords))
    };
    let has = |list: &[String], name: &str| list.iter().any(|item| item == name);
    let (leaves, leaf_paths) = exported("leaves")?;
    eprintln!("keywords, leaves only: {leaves:?} {leaf_paths:?}");
    check(
        has(&leaves, "Copenhagen")
            && !["Places", "Denmark", "København"]
                .iter()
                .any(|name| has(&leaves, name))
            && leaf_paths.is_empty(),
        "leaves only writes Copenhagen alone and no paths",
    )?;
    let (subjects, paths) = exported("hierarchy")?;
    eprintln!("keywords, with hierarchy: {subjects:?} {paths:?}");
    check(
        ["Copenhagen", "Places", "København"]
            .iter()
            .all(|name| has(&subjects, name))
            && !has(&subjects, "Denmark"),
        "with hierarchy writes Copenhagen, Places and its synonym, not Denmark",
    )?;
    check(
        has(&paths, "Places") && !paths.iter().any(|path| path.contains("Denmark")),
        "the path is cut at the excluded Denmark",
    )?;
    client.execute(
        "library.source",
        json!({ "kind": "keyword", "id": denmark["id"] }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    Ok(2)
}
