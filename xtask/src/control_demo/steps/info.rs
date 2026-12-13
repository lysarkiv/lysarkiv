use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let client = demo.client.as_mut().expect("connected demo");
    info(client)
}

/// Settles after the "1:2" click and checks the view is at half size.
/// The filter bar through `library.filter` and its chips (#109): picks
/// only, then rejects too by clicking the chip, then clear; an index past
/// the grid is an error.
/// The title, keyword and city `info_edit` gives the first photo, which the
/// export then embeds.
fn info(client: &mut Client) -> Result<(), Box<dyn Error>> {
    client.execute("library.select", json!({ "index": 0 }))?;
    let hidden = client.call("ui.inspect", json!({}))?;
    let titles = |info: &Value| -> Vec<String> {
        info["sections"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|section| section["title"].as_str().map(str::to_owned))
            .collect()
    };
    check(
        hidden["layout"]["info"] == false && hidden["info"]["shown"] == false,
        "the Info panel starts hidden",
    )?;
    check(
        !titles(&hidden["info"]).is_empty(),
        "ui.inspect reports the current photo's metadata while the panel is hidden",
    )?;
    let grid_width = |client: &mut Client| -> Result<f64, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": "grid" }))?;
        found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == "grid"))
            .and_then(|widget| number(&widget["rect"]["width"]))
            .ok_or_else(|| "no grid widget".into())
    };
    let full = grid_width(client)?;

    client.execute("view.info", json!({ "shown": true }))?;
    let shot = client.screenshot("01-info")?;
    let info = &shot["inspect"]["info"];
    let sections = titles(info);
    let photo = info["photo"].as_str().unwrap_or_default().to_lowercase();
    eprintln!("info for {photo}: {sections:?}");
    check(
        shot["inspect"]["layout"]["info"] == true && info["shown"] == true,
        "View ▸ Show Info shows the panel",
    )?;
    for title in ["Camera & Lens", "Exposure", "Capture", "File"] {
        check(
            sections.iter().any(|section| section == title),
            &format!("the Info panel has a {title} section"),
        )?;
    }
    if photo.ends_with(".raf") {
        let recipe = info["sections"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|section| section["title"] == "Fujifilm recipe");
        let film = recipe
            .and_then(|recipe| recipe["rows"].as_array())
            .and_then(|rows| rows.iter().find(|row| row["label"] == "Film simulation"))
            .and_then(|row| row["value"].as_str());
        eprintln!("film simulation: {film:?}");
        check(film.is_some(), "a RAF shows its Fujifilm recipe")?;
        check(
            info["details"]["fujifilm"].is_object(),
            "ui.inspect has the recipe as recorded",
        )?;
    }
    let found = client.call("ui.widgets", json!({ "contains": "info" }))?;
    let panel = found["widgets"]
        .as_array()
        .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == "info"))
        .map(|widget| widget["rect"].clone())
        .ok_or("no info widget")?;
    let edge = |key: &str, size: &str| {
        number(&panel[key]).unwrap_or(f64::NAN) + number(&panel[size]).unwrap_or(f64::NAN)
    };
    let (window_width, window_height) = (
        number(&found["window"]["width"]).ok_or("no window width")?,
        number(&found["window"]["height"]).ok_or("no window height")?,
    );
    check(
        edge("x", "width") <= window_width + 1.0 && edge("y", "height") <= window_height + 1.0,
        &format!("the Info panel fits the window: {panel}"),
    )?;
    check(
        grid_width(client)? < full - 100.0,
        "the grid gives the Info panel its width",
    )?;
    client.check_labelled("the Info panel")?;
    info_edit(client, &photo)?;

    client.execute("view.info", json!({ "shown": false }))?;
    let back = client.call("ui.inspect", json!({}))?;
    check(
        back["layout"]["info"] == false,
        "View ▸ Show Info hides it again",
    )?;
    check(
        (grid_width(client)? - full).abs() < 1.0,
        "the grid takes its width back",
    )?;
    Ok(())
}

/// `01-info-edit.png` (#191, phase 2): Edit Metadata gives the first photo
/// a title, keywords and a city in the catalog; the search and keyword
/// filters find it, and clearing them shows every photo again.
fn info_edit(client: &mut Client, photo: &str) -> Result<(), Box<dyn Error>> {
    client.execute("info.edit", json!({ "on": true }))?;
    for (field, value) in [
        ("title", DEMO_TITLE),
        ("keywords", &format!("{DEMO_KEYWORD}, harbour")),
        ("city", DEMO_CITY),
    ] {
        client.execute("info.set", json!({ "field": field, "value": value }))?;
    }
    let shot = client.screenshot("01-info-edit")?;
    let edit = &shot["inspect"]["info"]["edit"];
    let value = |id: &str| -> String {
        edit["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|field| field["id"] == id)
            .and_then(|field| field["value"].as_str())
            .unwrap_or_default()
            .to_owned()
    };
    eprintln!("edited: {}", edit["fields"]);
    check(
        edit["open"] == true && edit["photos"] == 1,
        "Edit Metadata is open for the selected photo",
    )?;
    check(value("title") == DEMO_TITLE, "the title is stored")?;
    // Keywords are listed in name order (#228 step 2).
    let mut keywords: Vec<String> = value("keywords").split(", ").map(str::to_owned).collect();
    keywords.sort();
    check(
        keywords == ["harbour", DEMO_KEYWORD] && value("city") == DEMO_CITY,
        "the keywords and city are stored",
    )?;
    client.check_labelled("the Edit Metadata fields")?;
    let found = client.call("ui.widgets", json!({ "contains": "info.field" }))?;
    let window_height = number(&found["window"]["height"]).ok_or("no window height")?;
    let fields: Vec<&Value> = found["widgets"].as_array().into_iter().flatten().collect();
    check(
        fields.len() >= 10,
        "Edit Metadata has the descriptive fields",
    )?;
    let title = fields
        .iter()
        .find(|widget| widget["id"] == "info.field.title")
        .ok_or("no title field")?;
    check(
        number(&title["rect"]["y"]).unwrap_or(f64::NAN)
            + number(&title["rect"]["height"]).unwrap_or(f64::NAN)
            <= window_height,
        "the title field is inside the 13\" window",
    )?;

    let shown = |client: &mut Client, filter: Value| -> Result<u64, Box<dyn Error>> {
        client.execute("library.filter", filter)?;
        let inspect = client.call("ui.inspect", json!({}))?;
        Ok(inspect["library"]["shown"].as_u64().unwrap_or(0))
    };
    let title_words = DEMO_TITLE.to_lowercase();
    check(
        shown(client, json!({ "text": title_words }))? == 1,
        "searching the title finds the photo",
    )?;
    let stem = photo.rsplit_once('.').map_or(photo, |(stem, _)| stem);
    check(
        shown(client, json!({ "text": stem.to_uppercase() }))? >= 1,
        "searching the file name finds the photo",
    )?;
    check(
        shown(
            client,
            json!({ "text": "", "keyword": DEMO_KEYWORD.to_uppercase(), "on": true }),
        )? == 1,
        "the keyword filter finds the photo",
    )?;
    client.execute("library.filter", json!({ "clear": true }))?;
    client.execute("info.edit", json!({ "on": false }))?;
    Ok(())
}
