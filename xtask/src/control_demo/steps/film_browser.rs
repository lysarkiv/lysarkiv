use super::*;

pub(super) fn run(demo: &mut Demo<'_>) -> Result<(), Box<dyn Error>> {
    let Some(source) = lysarkiv_env::var_os("LYSARKIV_FILM_PACK") else {
        if std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref() == Ok("1") {
            return Err("Set LYSARKIV_FILM_PACK to the starter pack ZIP.".into());
        }
        eprintln!(
            "Skipping the Film browser demo: set LYSARKIV_FILM_PACK to the starter pack ZIP."
        );
        return Ok(());
    };
    let client = demo.client.as_mut().expect("connected demo");
    if client.call("ui.inspect", json!({}))?["mode"] != "develop" {
        client.execute("view.develop", json!({}))?;
        client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    }
    client.execute(
        "develop.section",
        json!({"section": "presets", "expanded": true}),
    )?;
    client.execute("develop.preset.filter", json!({"text": ""}))?;
    let names: Vec<String> = (1..=18)
        .map(|index| format!("Browser Look {index:02}"))
        .collect();
    for name in &names {
        client.execute(
            "develop.preset.save",
            json!({"name": name, "group": "Demo Looks"}),
        )?;
    }
    show_panel_row(client, "preset.resize")?;
    client.call(
        "ui.drag",
        json!({"id": "preset.resize", "dx": 0, "dy": -66}),
    )?;
    for theme in ["graphite", "warm"] {
        client.execute("appearance.theme", json!({"name": theme}))?;
        client.screenshot(&format!("presets-list-{theme}"))?;
    }
    for name in &names {
        client.execute(
            "develop.preset.delete",
            json!({"name": name, "group": "Demo Looks"}),
        )?;
    }
    client.execute(
        "develop.section",
        json!({"section": "presets", "expanded": false}),
    )?;

    let zip = demo.dir.join("film-browser-starter.zip");
    fs::copy(source, &zip)?;
    client.execute("film.pack.install", json!({"path": zip}))?;
    client.execute("develop.panel.move", json!({"section": "film", "to": 0}))?;
    if demo.only {
        client.execute("develop.panel.move", json!({"section": "light", "to": 1}))?;
        client.execute(
            "develop.section",
            json!({"section": "film", "expanded": false}),
        )?;
        client.execute(
            "develop.section",
            json!({"section": "light", "expanded": false}),
        )?;
        client.execute("appearance.theme", json!({"name": "graphite"}))?;
        show_panel_row(client, "develop.section.film")?;
        let shot = client.screenshot("film-no-stock")?;
        check(
            shot["inspect"]["film"]["look"].is_null(),
            "no film stock is picked",
        )?;
    }
    client.execute(
        "develop.section",
        json!({"section": "film", "expanded": true}),
    )?;
    let inspect = client.call("ui.inspect", json!({}))?;
    let film = &inspect["film"];
    let stocks = film["stocks"].as_array().ok_or("No Film stocks.")?;
    let stock = |name| {
        stocks
            .iter()
            .find(|stock| stock["name"] == name)
            .ok_or("Missing starter stock.")
    };
    let portra = stock("Kodak Portra 400")?;
    client.execute("develop.film.stock", json!({"sha256": portra["sha256"]}))?;

    if let Some(rows) = film["browser"]["rows"].as_array() {
        let index = rows
            .iter()
            .position(|row| row["name"] == "Kodak Gold 200")
            .ok_or("Missing Gold row.")?;
        let row = format!("develop.film.row.{index}");
        show_panel_row(client, &row)?;
        client.call("ui.hover", json!({"id": row}))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let hovered = loop {
            let live = client.call("ui.inspect", json!({}))?;
            if live["film"]["browser"]["previewing"] == true {
                break live;
            }
            check(
                Instant::now() < deadline,
                "resting on a film previews it within 10 s",
            )?;
            std::thread::sleep(Duration::from_millis(50));
        };
        check(
            hovered["film"]["look"]["stock"]["name"] == "Kodak Gold 200",
            "hover previews the film on the open photo",
        )?;
        client.call("ui.hover", json!({"id": "develop.viewport"}))?;
        let left = client.call("ui.inspect", json!({}))?;
        check(
            left["film"]["browser"]["previewing"] == false
                && left["film"]["look"]["stock"]["name"] == "Kodak Portra 400"
                && left["history"]["undo"] == hovered["history"]["undo"],
            "leaving the film list restores the original look without a step",
        )?;
        let menu = format!("develop.film.menu.{index}");
        show_panel_row(client, &menu)?;
        client.call("ui.click", json!({"id": menu}))?;
        client.call(
            "ui.click",
            json!({"id": format!("develop.film.favourite.{index}")}),
        )?;
        show_panel_row(client, "develop.film.resize")?;
        client.call(
            "ui.drag",
            json!({"id": "develop.film.resize", "dx": 0, "dy": -66}),
        )?;
    } else {
        // Run this step with the previous app to capture the same photo and stocks.
        show_panel_row(client, "develop.film.previews")?;
        client.call("ui.click", json!({"id": "develop.film.previews"}))?;
        show_panel_row(client, "develop.film.stock")?;
    }
    for theme in ["graphite", "warm"] {
        client.execute("appearance.theme", json!({"name": theme}))?;
        client.screenshot(&format!("film-list-{theme}"))?;
    }
    if let Some(rows) = client.call("ui.inspect", json!({}))?["film"]["browser"]["rows"].as_array()
        && let Some(index) = rows
            .iter()
            .position(|row| row["group"] == "favourites" && row["name"] == "Kodak Gold 200")
    {
        let menu = format!("develop.film.menu.{index}");
        show_panel_row(client, &menu)?;
        client.call("ui.click", json!({"id": menu}))?;
        client.call(
            "ui.click",
            json!({"id": format!("develop.film.favourite.{index}")}),
        )?;
        show_panel_row(client, "develop.film.resize")?;
        client.call("ui.click", json!({"id": "develop.film.resize", "count": 2}))?;
    }
    client.execute("edit.undo", json!({}))?;
    client.execute("film.pack.remove", json!({"id": "starter-1.0.0"}))?;
    client.execute(
        "develop.section",
        json!({"section": "film", "expanded": false}),
    )?;
    client.execute(
        "develop.section",
        json!({"section": "presets", "expanded": true}),
    )?;
    client.execute("develop.panel.reset", json!({}))?;
    client.execute("appearance.theme", json!({"name": "graphite"}))?;
    fs::remove_file(zip)?;
    Ok(())
}
