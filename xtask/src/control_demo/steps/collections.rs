use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    collections(client, demo.photos, demo.folder)
}

/// Collections (#228), in the grid: the Archive sidebar shows CATALOG and
/// COLLECTIONS beside it, B puts the selected photo in the Quick
/// Collection (●) and takes it out again; New Collection… with the
/// selection makes "Book" the target collection; shown as the source, the
/// grid holds its photos only, and removing one (Delete) takes it out of
/// the collection, never off the disk, as one undo step.
/// `02-collections-sidebar.png`, `02-collection-source.png`.
fn collections(client: &mut Client, photos: u64, folder: &Path) -> Result<(), Box<dyn Error>> {
    let inspect = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["library"].clone())
    };
    let library = inspect(client)?;
    check(
        library["sidebar"]["shown"] == true
            && library["sidebar"]["sections"]["catalog"] == true
            && library["sidebar"]["sections"]["collections"] == true,
        "the Archive sidebar shows ARCHIVE and COLLECTIONS",
    )?;
    check(
        library["source"]["kind"] == "folder",
        "the opened folder is the source",
    )?;
    check(
        library["target_collection"]["name"] == "Quick Collection",
        "the Quick Collection is the target",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.collection.toggle", json!({}))?;
    check(
        inspect(client)?["in_target"] == true,
        "B puts the photo in the Quick Collection",
    )?;
    client.execute("library.collection.toggle", json!({}))?;
    check(
        inspect(client)?["in_target"] == false,
        "B again takes it out",
    )?;

    let book = photos.min(2);
    if book == 2 {
        client.execute("library.select", json!({ "index": 1, "extend": true }))?;
    }
    client.execute(
        "library.collection.new",
        json!({ "name": "Book", "add": "selection", "target": true }),
    )?;
    let shot = client.screenshot("02-collections-sidebar")?;
    let library = &shot["inspect"]["library"];
    eprintln!(
        "sidebar {} px: {}",
        library["sidebar"]["width"],
        library["sidebar"]["rows"]
            .as_array()
            .map(|rows| rows
                .iter()
                .map(|row| format!("{} {}", row["name"], row["count"]))
                .collect::<Vec<_>>()
                .join(", "))
            .unwrap_or_default()
    );
    check(
        library["target_collection"]["name"] == "Book" && library["in_target"] == true,
        "New Collection… makes Book the target, with the selection in it",
    )?;
    let id = library["target_collection"]["id"].clone();
    client.execute("library.source", json!({ "kind": "collection", "id": id }))?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let library = &shown["inspect"]["library"];
    check(
        library["source"]["kind"] == "collection"
            && library["source"]["name"] == "Book"
            && library["photos"] == book,
        &format!(
            "the grid shows Book's {book} photos ({})",
            library["source"]
        ),
    )?;
    client.screenshot("02-collection-source")?;
    client.check_labelled("the Archive sidebar")?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.collection.remove", json!({}))?;
    check(
        inspect(client)?["photos"] == book - 1,
        "Delete takes the photo out of the collection",
    )?;
    client.execute("library.undo", json!({}))?;
    check(inspect(client)?["photos"] == book, "undo puts it back")?;
    client.execute("library.source", json!({ "kind": "all" }))?;
    let all = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        all["inspect"]["library"]["photos"] == photos,
        "All Photos shows every photo, none removed",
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
