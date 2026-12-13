use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    smart_collections(client, demo.folder)
}

/// Smart collections (#228 step 5): one made by command, of this step's
/// own rules (five stars in the opened folder), shows in COLLECTIONS with
/// its gear and a count that follows a rating; Edit Rules… opens the
/// editor with its live count; a rules change is one undo step. The
/// rating and the collection are undone and deleted again, so later
/// steps see the catalog as before.
fn smart_collections(client: &mut Client, folder: &Path) -> Result<(), Box<dyn Error>> {
    let inspect = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["library"].clone())
    };
    let row = |library: &Value, key: &str| -> Value {
        library["sidebar"]["rows"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["key"] == key).cloned())
            .unwrap_or(Value::Null)
    };
    // The sidebar's count once the counter has caught up.
    let counted = |client: &mut Client, key: &str, what: &str| -> Result<u64, Box<dyn Error>> {
        let started = Instant::now();
        loop {
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
            let library = inspect(client)?;
            if let Some(count) = row(&library, key)["count"]
                .as_str()
                .and_then(|count| count.replace([',', '.', ' '], "").parse().ok())
            {
                return Ok(count);
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!("timed out waiting for {what}").into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let path = folder.to_str().ok_or("the folder is not UTF-8")?;
    let rules = |stars: u64| {
        json!({ "match": "all", "rules": [
            { "field": "folder", "op": "in", "value": path },
            { "field": "rating", "op": "gte", "value": stars },
        ] })
    };

    client.execute(
        "library.collection.new",
        json!({ "name": "Demo Five Stars", "kind": "smart", "rules": rules(5) }),
    )?;
    let library = inspect(client)?;
    let id = library["collections"]
        .as_array()
        .and_then(|list| list.iter().find(|item| item["name"] == "Demo Five Stars"))
        .map(|item| item["id"].clone())
        .ok_or("no smart collection Demo Five Stars")?;
    let key = format!("collection.{id}");
    check(
        row(&library, &key)["kind"] == "smart",
        "the smart collection shows in COLLECTIONS",
    )?;
    let before = counted(client, &key, "the smart collection's count")?;

    // Five stars on the first photo: the count follows.
    client.execute("library.select", json!({ "index": 0 }))?;
    let stars = inspect(client)?["culling"]["rating"].as_u64().unwrap_or(0);
    client.execute("cull.rate", json!({ "stars": 5 }))?;
    let expected = before + u64::from(stars < 5);
    let started = Instant::now();
    while counted(client, &key, "the recount")? != expected {
        check(
            started.elapsed() < Duration::from_millis(SETTLE_TIMEOUT_MS),
            &format!("the count follows the rating to {expected}"),
        )?;
        std::thread::sleep(Duration::from_millis(100));
    }
    client.screenshot("02-smart-sidebar")?;
    client.execute("library.undo", json!({}))?;
    check(
        inspect(client)?["culling"]["rating"] == stars,
        "undo puts the rating back",
    )?;

    // Edit Rules…: the editor, with its live count.
    client.execute("library.collection.rules", json!({ "collection": id }))?;
    let started = Instant::now();
    let shot = loop {
        let shot = client.screenshot("02-smart-editor")?;
        let editor = &shot["inspect"]["library"]["smart_editor"];
        check(
            editor["editing"] == id,
            "Edit Rules… opens the editor on its rules",
        )?;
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
    eprintln!(
        "smart editor: {} ({} ms)",
        shot["inspect"]["library"]["smart_editor"]["count"],
        shot["inspect"]["library"]["smart_editor"]["count_ms"]
    );
    client.check_labelled("the smart collection editor")?;
    client.call("ui.click", json!({ "id": "smart.rule.0.value" }))?;
    let picker = client.screenshot("02-smart-folder-picker")?;
    let value = picker["inspect"]["library"]["smart_editor"]["rows"][0]["value"]
        .as_str()
        .ok_or("no selected folder")?;
    let place: Value = serde_json::from_str(value)?;
    check(
        place["volume"].is_i64() && place["path"].is_string(),
        "the folder picker keeps a volume-relative value, not an absolute path",
    )?;
    client.call(
        "ui.click",
        json!({ "id": format!("smart.rule.0.value.{value}") }),
    )?;
    client.check_labelled("the folder picker")?;
    client.call("ui.click", json!({ "id": "smart.dialog.cancel" }))?;
    check(
        inspect(client)?["smart_editor"].is_null(),
        "Cancel closes the editor",
    )?;

    // A rules change is one undo step.
    client.execute(
        "library.collection.rules",
        json!({ "collection": id, "rules": rules(0) }),
    )?;
    let all = counted(client, &key, "the new rules' count")?;
    check(all > 0, "every photo in the folder has at least no stars")?;
    client.execute("library.undo", json!({}))?;
    let started = Instant::now();
    while counted(client, &key, "the undone rules' count")? != before {
        check(
            started.elapsed() < Duration::from_millis(SETTLE_TIMEOUT_MS),
            "undo restores the rules",
        )?;
        std::thread::sleep(Duration::from_millis(100));
    }

    client.execute("library.collection.delete", json!({ "collection": id }))?;
    check(
        row(&inspect(client)?, &key).is_null(),
        "the smart collection is deleted again",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    Ok(())
}
