use super::*;

// A synthetic XMP sidecar: a title and a GPS position in the published
// `exif` namespace. Written only into this step's own folder.
const SIDECAR: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"
  xmlns:exif="http://ns.adobe.com/exif/1.0/"
  exif:GPSLatitude="37,47.738N" exif:GPSLongitude="122,23.623W">
<dc:title><rdf:Alt><rdf:li xml:lang="x-default">Ferry Building, from a sidecar</rdf:li></rdf:Alt></dc:title>
</rdf:Description>
</rdf:RDF>
</x:xmpmeta>"#;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    // Later steps expect the catalog, source, selection and Info as this
    // step found them.
    let start = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
        .clone();
    let source = fs::read_dir(demo.folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|path| path.extension().is_some_and(|ext| ext == "pef"))
        .ok_or("the metadata demo needs a PEF fixture")?;
    let folder = demo.dir.join("metadata-fresh");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder)?;
    let photo = folder.join("sidecar-demo.pef");
    if fs::hard_link(&source, &photo).is_err() {
        fs::copy(&source, &photo)?;
    }
    fs::write(photo.with_extension("xmp"), SIDECAR)?;
    client.execute("library.open_folder", json!({ "path": folder }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("view.info", json!({ "shown": true }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let report = client.call("ui.inspect", json!({}))?;
    let row = |label: &str| {
        report["info"]["sections"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|section| section["rows"].as_array().into_iter().flatten())
            .find(|row| row["label"] == label)
            .map(|row| row["value"].clone())
    };
    check(
        row("Sidecar state").is_some_and(|value| value == "Read (catalog edits take priority)"),
        "Info reports the sidecar as read",
    )?;
    check(
        row("Position").is_some_and(|value| value.as_str().is_some_and(|text| !text.is_empty())),
        "Info shows the sidecar's GPS position",
    )?;
    check(
        row("Title").is_some_and(|value| value == "Ferry Building, from a sidecar"),
        "Info shows the sidecar's title",
    )?;
    client.call("ui.scroll", json!({"id": "info.rows", "dx": 0, "dy": -2400}))?;
    client.screenshot("01-metadata-sidecar-state")?;
    client.call("ui.scroll", json!({"id": "info.rows", "dx": 0, "dy": 2400}))?;

    // Remove from Catalog… never touches the files; delete them after.
    client.execute(
        "library.folder.remove",
        json!({ "folder": folder.to_str().ok_or("not UTF-8")?, "confirm": true }),
    )?;
    fs::remove_dir_all(&folder)?;
    let source = &start["library"]["source"];
    let mut params = json!({ "kind": source["kind"] });
    for key in ["path", "id"] {
        if !source[key].is_null() && (key == "path" || source["kind"] != "folder") {
            params[key] = source[key].clone();
        }
    }
    client.execute("library.source", params)?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    if let Some(index) = start["library"]["selected"].as_u64() {
        client.execute("library.select", json!({ "index": index }))?;
    }
    client.execute("view.info", json!({ "shown": start["layout"]["info"] }))?;

    client.execute("library.import.open", json!({"path": demo.folder}))?;
    let report = client.call("ui.inspect", json!({}))?;
    check(
        report["library"]["import"]["sheet"]["adopt_file_culling"] == true,
        "first-index ratings and labels are checked by default",
    )?;
    client.screenshot("01-metadata-import-option")?;
    client.execute("library.import.file_culling", json!({"on": false}))?;
    let report = client.call("ui.inspect", json!({}))?;
    check(
        report["library"]["import"]["sheet"]["adopt_file_culling"] == false,
        "the import option can be disabled",
    )?;
    client.execute("library.import.file_culling", json!({"on": true}))?;
    client.execute("library.import.cancel", json!({}))?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
        .clone();
    for key in ["source", "photos", "selected"] {
        check(
            back["library"][key] == start["library"][key],
            &format!("the Library's {key} is as before the metadata step"),
        )?;
    }
    Ok(())
}
