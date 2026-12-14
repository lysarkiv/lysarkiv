use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    smart_descriptive(client, demo.folder)
}

const CITY: &str = "Copenhagen";
const COUNTRY: &str = "Denmark";

/// Search and smart rules on creator, copyright and place (#191 D): the
/// first photo gets a city and a country in the catalog; searching the
/// city finds it; a smart collection of "City is", "Country is" and "Has
/// location" counts it, and its editor shows those rules. Undo then
/// takes back the delete, the collection and both edits.
fn smart_descriptive(client: &mut Client, folder: &Path) -> Result<(), Box<dyn Error>> {
    let inspect = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        client.call("ui.inspect", json!({}))
    };
    let field = |inspect: &Value, id: &str| -> String {
        inspect["info"]["edit"]["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|field| field["id"] == id)
            .and_then(|field| field["value"].as_str())
            .unwrap_or_default()
            .to_owned()
    };

    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("info.edit", json!({ "on": true }))?;
    let before = inspect(client)?;
    let (city, country) = (field(&before, "city"), field(&before, "country"));
    client.execute("info.set", json!({ "field": "city", "value": CITY }))?;
    client.execute("info.set", json!({ "field": "country", "value": COUNTRY }))?;
    client.execute("info.edit", json!({ "on": false }))?;

    // The search finds the photo by its city, not only by keywords.
    client.execute("library.filter", json!({ "text": CITY.to_lowercase() }))?;
    let shot = client.screenshot("02-search-city")?;
    let library = &shot["inspect"]["library"];
    eprintln!("search {CITY}: {} shown", library["shown"]);
    check(
        library["shown"] == 1,
        "searching the city finds the photo",
    )?;
    client.execute("library.filter", json!({ "clear": true }))?;

    let path = folder.to_str().ok_or("the folder is not UTF-8")?;
    client.execute(
        "library.collection.new",
        json!({ "name": "Demo Copenhagen", "kind": "smart", "rules": {
            "match": "all", "rules": [
                { "field": "folder", "op": "in", "value": path },
                { "field": "city", "op": "is", "value": CITY },
                { "field": "country", "op": "is", "value": COUNTRY },
                { "field": "has_location", "op": "is", "value": true },
            ] } }),
    )?;
    let id = inspect(client)?["library"]["collections"]
        .as_array()
        .and_then(|list| list.iter().find(|item| item["name"] == "Demo Copenhagen"))
        .map(|item| item["id"].clone())
        .ok_or("no smart collection Demo Copenhagen")?;

    // Edit Rules…: the new fields, with their live count.
    client.execute("library.collection.rules", json!({ "collection": id }))?;
    let started = Instant::now();
    let shot = loop {
        let shot = client.screenshot("02-smart-descriptive-editor")?;
        let editor = &shot["inspect"]["library"]["smart_editor"];
        if editor["count"]
            .as_str()
            .is_some_and(|count| count.ends_with("match"))
        {
            break shot;
        }
        check(
            started.elapsed() < Duration::from_millis(SETTLE_TIMEOUT_MS),
            "the editor counts its rules",
        )?;
        std::thread::sleep(Duration::from_millis(100));
    };
    let editor = &shot["inspect"]["library"]["smart_editor"];
    eprintln!("smart editor: {}", editor["count"]);
    let fields: Vec<&str> = editor["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["field"].as_str())
        .collect();
    check(
        fields == ["folder", "city", "country", "has_location"],
        "the editor shows the city, country and location rules",
    )?;
    check(
        editor["count"] == "1 photo match",
        "the rules match the edited photo",
    )?;
    client.check_labelled("the smart collection editor")?;
    client.call("ui.click", json!({ "id": "smart.dialog.cancel" }))?;

    // Undo the delete, the new collection, the country and the city.
    client.execute("library.collection.delete", json!({ "collection": id }))?;
    for _ in 0..4 {
        client.execute("library.undo", json!({}))?;
    }
    client.execute("info.edit", json!({ "on": true }))?;
    let after = inspect(client)?;
    check(
        field(&after, "city") == city && field(&after, "country") == country,
        "undo puts the city and country back",
    )?;
    check(
        !after["library"]["collections"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|item| item["name"] == "Demo Copenhagen"),
        "the smart collection is gone again",
    )?;
    client.execute("info.edit", json!({ "on": false }))?;
    client.execute("library.select", json!({ "index": 0 }))?;
    Ok(())
}
